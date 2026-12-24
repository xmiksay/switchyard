//! Shared setup for the delegation tests: the real router with the mock IdP as the login IdP,
//! a fixture upstream that records the `Authorization` header it received, and session-API
//! helpers to define services, authorizations, instances and endpoints.
#![allow(dead_code)]

use anyhow::Result;
use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};

use switchyard::server::AppState;

use crate::common::ScratchDb;
use crate::fixture::{Behavior, Fixture};
use crate::idp::MockIdp;
use crate::{flow, wire};

pub struct D {
    pub db: ScratchDb,
    pub idp: MockIdp,
    pub fixture: Fixture,
    pub state: AppState,
    pub router: Router,
}

pub async fn setup() -> Result<Option<D>> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(None);
    };
    db.migrate_up().await?;
    let idp = MockIdp::start().await;
    idp.set_azp("mcp-client");
    let fixture = Fixture::start().await;
    fixture.set("/whoami", Behavior::Json(json!({"ok": true})));
    let state = flow::state(&idp, &db.conn)?;
    let router = switchyard::server::build_router(state.clone());
    Ok(Some(D {
        db,
        idp,
        fixture,
        state,
        router,
    }))
}

pub async fn call(
    router: &Router,
    cookie: &str,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::COOKIE, cookie);
    let body = match body {
        Some(v) => {
            b = b.header(header::CONTENT_TYPE, "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let (status, _, bytes) = wire::send(router, b.body(body).expect("request")).await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

pub async fn created(router: &Router, cookie: &str, uri: &str, body: Value) {
    let (status, resp) = call(router, cookie, Method::POST, uri, Some(body.clone())).await;
    assert_eq!(status, StatusCode::CREATED, "{uri} {body}: {resp:?}");
}

impl D {
    /// Approves every open change set as `cookie` (an approver or admin) through the approval
    /// screen's routes — the space changes only that way (roadmap 2c).
    pub async fn approve_all(&self, cookie: &str) {
        let (status, sets) = call(&self.router, cookie, Method::GET, "/api/changes", None).await;
        assert_eq!(status, StatusCode::OK, "{sets:?}");
        for set in sets.as_array().cloned().unwrap_or_default() {
            let version = set["entries"][0]["version_id"].as_str().expect("version");
            let (status, resp) = call(
                &self.router,
                cookie,
                Method::POST,
                &format!("/api/changes/{version}/approve"),
                Some(json!({"set_hash": set["set_hash"]})),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "approving: {resp:?}");
        }
    }

    /// A space service over the fixture with one `whoami` read call, approved.
    pub async fn space_service(&self, admin: &str) {
        let base = self.fixture.base_url().to_string();
        let origin = base.trim_end_matches('/').to_owned();
        created(
            &self.router,
            admin,
            "/api/services",
            json!({"slug": "crm", "scope": "space", "base_url": base, "origin_allowlist": [origin],
                   "timeout_ms": 5000, "max_concurrency": 4, "max_response_bytes": 100000}),
        )
        .await;
        created(
            &self.router,
            admin,
            "/api/api_calls",
            json!({"slug": "whoami", "scope": "space", "service": "crm", "method": "GET",
                   "path_template": "/whoami", "access": "read"}),
        )
        .await;
        self.approve_all(admin).await;
    }

    /// An instance over `crm` with `authorization` and `scopes`, and an endpoint listing it — in
    /// the space, approved by `cookie` (who must be an approver or admin there).
    pub async fn instance_and_endpoint(
        &self,
        cookie: &str,
        scope: &str,
        instance: &str,
        authorization: &str,
        scopes: &[&str],
        endpoint: &str,
    ) {
        created(
            &self.router,
            cookie,
            "/api/instances",
            json!({"slug": instance, "scope": scope, "service": "crm",
                   "authorization": authorization, "scopes": scopes}),
        )
        .await;
        created(
            &self.router,
            cookie,
            "/api/endpoints",
            json!({"slug": endpoint, "scope": scope, "items": [{"instance": instance}],
                   "aliases": {format!("whoami-{instance}"): {"method": {"instance": instance, "method": "whoami"}}}}),
        )
        .await;
        if scope == "space" {
            self.approve_all(cookie).await;
        }
    }

    /// Test-runs `whoami` through `endpoint`; the run's status and the header the upstream got.
    pub async fn whoami(&self, cookie: &str, endpoint: &str) -> (Value, Option<String>) {
        let before = self.fixture.seen().len();
        let (status, body) = call(
            &self.router,
            cookie,
            Method::POST,
            "/api/api_calls/whoami/test",
            Some(json!({"args": {}, "endpoint": endpoint})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body:?}");
        let seen = self.fixture.seen();
        let header = seen
            .get(before)
            .and_then(|r| r.headers.get("authorization").cloned());
        (body, header)
    }

    /// The `errors[]` of run `run_id`, as recorded.
    pub async fn run_errors(&self, run_id: &str) -> Value {
        let (detail, _) = self
            .state
            .stores()
            .run()
            .get(
                &switchyard::store::RunVisibility::All,
                run_id.parse().expect("uuid"),
            )
            .await
            .expect("run read")
            .expect("run recorded");
        detail.errors.unwrap_or(Value::Null)
    }
}

pub const REDIRECT_URI: &str = "https://client.example/cb";

/// Registers an OAuth client; its id.
pub async fn register_client(router: &Router) -> String {
    let body = json!({ "redirect_uris": [REDIRECT_URI], "client_name": "claude" });
    let (status, _, bytes) = wire::post_json(
        router,
        "/oauth/register",
        body.to_string().into_bytes(),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    serde_json::from_slice::<Value>(&bytes).expect("json")["client_id"]
        .as_str()
        .expect("client_id")
        .to_owned()
}

fn param(url: &str, name: &str) -> Option<String> {
    let parsed = url::Url::parse(url)
        .or_else(|_| url::Url::parse(&format!("http://x{url}")))
        .ok()?;
    parsed
        .query_pairs()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
}

/// Where an OAuth authorization ended for the client: a code, or an error.
#[derive(Debug)]
pub enum Outcome {
    Code(String),
    Error(String),
}

/// GET `/oauth/authorize` as the session, through consent and — for an OIDC user — the MCP
/// grant round at the mock IdP (followed like a browser would), to the client's redirect.
pub async fn authorize(
    router: &Router,
    idp_url: &str,
    cookie: &str,
    client_id: &str,
    challenge: &str,
    resource: Option<&str>,
) -> Outcome {
    authorize_with(
        router, idp_url, cookie, client_id, challenge, resource, None,
    )
    .await
}

/// [`authorize`], running `before_round` (if any) after the consent is approved and before the
/// browser comes back from the IdP — e.g. to expire the consent request mid-round.
pub async fn authorize_with(
    router: &Router,
    idp_url: &str,
    cookie: &str,
    client_id: &str,
    challenge: &str,
    resource: Option<&str>,
    before_round: Option<&ScratchDb>,
) -> Outcome {
    let mut pairs = vec![
        ("response_type", "code"),
        ("client_id", client_id),
        ("redirect_uri", REDIRECT_URI),
        ("code_challenge", challenge),
        ("code_challenge_method", "S256"),
        ("state", "cs"),
        ("scope", "mcp"),
    ];
    if let Some(r) = resource {
        pairs.push(("resource", r));
    }
    let (_, headers, _) = wire::get(
        router,
        &format!("/oauth/authorize?{}", wire::qs(&pairs)),
        Some(cookie),
    )
    .await;
    let mut next = wire::location(&headers);
    if let Some(request_id) = next.strip_prefix("/oauth/consent?request_id=") {
        let form = format!("request_id={request_id}&decision=approve");
        let (_, headers, _) = wire::post_form(router, "/oauth/consent", &form, Some(cookie)).await;
        next = wire::location(&headers);
        let mut flow = flow::set_cookie_value(&headers, flow::FLOW_COOKIE);
        if let Some(db) = before_round {
            expire_consent_requests(db).await;
        }
        // The grant round: IdP -> /login/oidc/callback, possibly twice (prompt=none, then
        // interactive).
        while next.starts_with(idp_url) {
            let response = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("client")
                .get(&next)
                .send()
                .await
                .expect("idp reachable");
            let back = response.headers()[reqwest::header::LOCATION]
                .to_str()
                .expect("location")
                .to_owned();
            let path = back
                .split_once("/login/oidc/callback")
                .map(|(_, rest)| format!("/login/oidc/callback{rest}"))
                .expect("back to the callback");
            let cookies = format!(
                "{cookie}; {}={}",
                flow::FLOW_COOKIE,
                flow.clone().unwrap_or_default()
            );
            let (_, headers, _) = wire::get(router, &path, Some(&cookies)).await;
            next = wire::location(&headers);
            flow = flow::set_cookie_value(&headers, flow::FLOW_COOKIE).or(flow);
        }
    }
    match (param(&next, "code"), param(&next, "error")) {
        (Some(code), _) => Outcome::Code(code),
        (None, Some(error)) => Outcome::Error(error),
        _ => panic!("authorization ended at {next}"),
    }
}

/// A full OAuth dance to an access token.
pub async fn oauth_token(
    router: &Router,
    idp_url: &str,
    cookie: &str,
    resource: Option<&str>,
) -> String {
    let client_id = register_client(router).await;
    let (verifier, challenge) = wire::pkce_pair();
    let Outcome::Code(code) =
        authorize(router, idp_url, cookie, &client_id, &challenge, resource).await
    else {
        panic!("authorization was refused");
    };
    let body = wire::qs(&[
        ("grant_type", "authorization_code"),
        ("code", &code),
        ("code_verifier", &verifier),
        ("redirect_uri", REDIRECT_URI),
        ("client_id", &client_id),
    ]);
    let (status, _, bytes) = wire::post_form(router, "/oauth/token", &body, None).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    serde_json::from_slice::<Value>(&bytes).expect("json")["access_token"]
        .as_str()
        .expect("access token")
        .to_owned()
}

/// `tools/call` of `tool` on `/mcp/{endpoint}` with a bearer; the HTTP status and JSON-RPC body.
pub async fn mcp_call(
    router: &Router,
    bearer: &str,
    endpoint: &str,
    tool: &str,
) -> (StatusCode, Value) {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                      "params": {"name": tool, "arguments": {}}});
    let (status, _, bytes) = wire::post_json(
        router,
        &format!("/mcp/{endpoint}"),
        body.to_string().into_bytes(),
        Some(bearer),
    )
    .await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn expire_consent_requests(db: &ScratchDb) {
    use sea_orm::{ConnectionTrait, Statement};
    db.conn
        .execute(Statement::from_string(
            db.conn.get_database_backend(),
            "UPDATE oauth_consent_requests SET expires_at = now() - interval '1 minute'".to_owned(),
        ))
        .await
        .expect("expire consent requests");
}
