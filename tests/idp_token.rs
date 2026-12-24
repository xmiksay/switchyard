//! Raw login-IdP access tokens on `/mcp` (identity §2, roadmap §4; 2a O4 deferred to 2b): only an
//! access token of the login IdP, signed with a key from its JWKS, for switchyard's audience,
//! from an allowed client (and tenant), of an existing account, with `member` in the token's own
//! claim. It delegates as itself and never reaches the control plane; the protected-resource
//! metadata names the login IdP as an authorization server.

mod common;
mod fixture;

#[path = "oidc_support/flow.rs"]
mod flow;
#[path = "oidc_support/idp.rs"]
mod idp;
#[path = "oidc_support/idp_grants.rs"]
mod idp_grants;
#[path = "oauth_support/wire.rs"]
mod wire;

mod delegation_support;

use anyhow::Result;
use axum::http::StatusCode;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};

use common::ScratchDb;
use delegation_support::{created, mcp_call};
use flow::login_as;
use idp::{CLIENT_ID, MockIdp};

struct T {
    db: ScratchDb,
    idp: MockIdp,
    fixture: fixture::Fixture,
    router: axum::Router,
}

async fn setup(extra: &[(&str, &str)]) -> Result<Option<T>> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(None);
    };
    db.migrate_up().await?;
    let idp = MockIdp::start().await;
    idp.set_azp("claude-code");
    let fixture = fixture::Fixture::start().await;
    fixture.set("/whoami", fixture::Behavior::Json(json!({"ok": true})));
    let state = flow::state_with(&idp, &db.conn, extra)?;
    let router = switchyard::server::build_router(state);
    Ok(Some(T {
        db,
        idp,
        fixture,
        router,
    }))
}

const ALLOWED: (&str, &str) = ("SY_OIDC_ALLOWED_CLIENTS", "claude-code");

async fn list(router: &axum::Router, token: &str, path: &str) -> (StatusCode, Value) {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
    let (status, _, bytes) =
        wire::post_json(router, path, body.to_string().into_bytes(), Some(token)).await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn a_valid_access_token_calls_and_delegates_as_itself() -> Result<()> {
    let Some(t) = setup(&[ALLOWED]).await? else {
        return Ok(());
    };
    // The account exists because Alice signed in once; her token's own claim decides.
    let alice = login_as(&t.router, &t.idp, "alice", &["member", "admin"])
        .await
        .expect("login");
    let base = t.fixture.base_url().to_string();
    created(&t.router, &alice, "/api/services", json!({"slug": "crm", "base_url": base, "origin_allowlist": [base.trim_end_matches('/')], "timeout_ms": 5000, "max_concurrency": 4, "max_response_bytes": 100000})).await;
    created(&t.router, &alice, "/api/api_calls", json!({"slug": "whoami", "service": "crm", "method": "GET", "path_template": "/whoami", "access": "read"})).await;
    created(
        &t.router,
        &alice,
        "/api/authorizations",
        json!({"slug": "te", "kind": "delegated", "flow": "token_exchange"}),
    )
    .await;
    created(
        &t.router,
        &alice,
        "/api/instances",
        json!({"slug": "crm-te", "service": "crm", "authorization": "te", "scopes": ["crm.read"]}),
    )
    .await;
    created(
        &t.router,
        &alice,
        "/api/endpoints",
        json!({"slug": "ep", "items": [{"instance": "crm-te"}]}),
    )
    .await;

    let token = t.idp.access_token_for(CLIENT_ID);
    let (status, body) = list(&t.router, &token, "/mcp/ep").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["error"].is_null(), "{body}");
    let (_, body) = mcp_call(&t.router, &token, "ep", "whoami").await;
    assert!(body["result"]["isError"].is_null(), "{body}");
    let header = t
        .fixture
        .seen()
        .last()
        .and_then(|r| r.headers.get("authorization").cloned())
        .expect("credential");
    assert!(
        header.starts_with("Bearer dt|token_exchange|alice|crm.read|"),
        "{header}"
    );

    // Never the control plane (T8).
    let (_, body) = list(&t.router, &token, "/mcp").await;
    assert_eq!(body["error"]["code"], json!(-32001), "{body}");

    // The protected-resource metadata names the login IdP as an authorization server.
    let (_, _, bytes) = wire::get(&t.router, "/.well-known/oauth-protected-resource", None).await;
    let doc: Value = serde_json::from_slice(&bytes)?;
    assert!(
        doc["authorization_servers"]
            .as_array()
            .unwrap()
            .contains(&json!(t.idp.base_url))
    );
    t.db.teardown().await
}

fn forge(claims: Value) -> String {
    idp_grants::sign_claims(&claims)
}

#[tokio::test]
async fn everything_but_a_good_access_token_is_refused() -> Result<()> {
    let Some(t) = setup(&[ALLOWED, ("SY_OIDC_TENANT_ID", "t1")]).await? else {
        return Ok(());
    };
    let alice = login_as(&t.router, &t.idp, "alice", &["member"])
        .await
        .expect("login");
    created(
        &t.router,
        &alice,
        "/api/endpoints",
        json!({"slug": "ep", "items": []}),
    )
    .await;
    let now = chrono::Utc::now().timestamp();
    let good = json!({"iss": t.idp.base_url, "sub": "alice", "aud": CLIENT_ID, "azp": "claude-code",
                      "tid": "t1", "scp": "access", "exp": now + 300, "perms": ["member"]});
    let ok = forge(good.clone());
    assert_eq!(
        list(&t.router, &ok, "/mcp/ep").await.0,
        StatusCode::OK,
        "the baseline passes"
    );

    let with = |k: &str, v: Value| {
        let mut c = good.clone();
        c[k] = v;
        forge(c)
    };
    let mut no_scope = good.clone();
    no_scope.as_object_mut().unwrap().remove("scp");
    let hs256 = jsonwebtoken::encode(
        &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256),
        &good,
        &jsonwebtoken::EncodingKey::from_secret(b"guess"),
    )?;
    let unsigned = format!(
        "{}.{}.",
        URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#),
        URL_SAFE_NO_PAD.encode(good.to_string())
    );
    let cases = [
        ("an ID token", with("nonce", json!("n"))),
        ("no access-token marker", forge(no_scope)),
        ("alg none", unsigned),
        ("HS256", hs256),
        ("a foreign client", with("azp", json!("other"))),
        ("a foreign audience", with("aud", json!("api://other"))),
        ("expired", with("exp", json!(now - 3600))),
        ("a foreign tenant", with("tid", json!("t2"))),
        (
            "a foreign issuer",
            with("iss", json!("https://evil.example.com")),
        ),
        ("an unknown subject", with("sub", json!("nobody"))),
        ("no member in the token", with("perms", json!(["admin"]))),
    ];
    for (what, token) in cases {
        let (status, _) = list(&t.router, &token, "/mcp/ep").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{what}");
    }

    // A disabled account is refused even with a good token.
    let user = switchyard::store::UserStore::new(t.db.conn.clone())
        .get_by_oidc_identity(&t.idp.base_url, "alice")
        .await?
        .expect("alice");
    switchyard::store::UserStore::new(t.db.conn.clone())
        .set_disabled(user.id, true)
        .await?;
    assert_eq!(
        list(&t.router, &ok, "/mcp/ep").await.0,
        StatusCode::UNAUTHORIZED
    );
    t.db.teardown().await
}

#[tokio::test]
async fn an_unknown_signing_key_refetches_the_jwks_at_most_once() -> Result<()> {
    let Some(t) = setup(&[ALLOWED]).await? else {
        return Ok(());
    };
    let alice = login_as(&t.router, &t.idp, "alice", &["member"])
        .await
        .expect("login");
    created(
        &t.router,
        &alice,
        "/api/endpoints",
        json!({"slug": "ep", "items": []}),
    )
    .await;
    assert_eq!(
        list(&t.router, &t.idp.access_token_for(CLIENT_ID), "/mcp/ep")
            .await
            .0,
        StatusCode::OK
    );
    let fetched = t.idp.jwks_fetches();
    t.idp.set_kid_override(Some("rotated-away"));
    let stranger = t.idp.access_token_for(CLIENT_ID);
    for _ in 0..3 {
        assert_eq!(
            list(&t.router, &stranger, "/mcp/ep").await.0,
            StatusCode::UNAUTHORIZED
        );
    }
    assert!(t.idp.jwks_fetches() <= fetched + 1, "rate-limited refetch");
    t.db.teardown().await
}

#[tokio::test]
async fn without_allowed_clients_raw_tokens_are_off() -> Result<()> {
    let Some(t) = setup(&[]).await? else {
        return Ok(());
    };
    let alice = login_as(&t.router, &t.idp, "alice", &["member"])
        .await
        .expect("login");
    created(
        &t.router,
        &alice,
        "/api/endpoints",
        json!({"slug": "ep", "items": []}),
    )
    .await;
    assert_eq!(
        list(&t.router, &t.idp.access_token_for(CLIENT_ID), "/mcp/ep")
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    t.db.teardown().await
}
