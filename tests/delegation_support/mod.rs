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
    /// A space service over the fixture with one `whoami` read call.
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
    }

    /// An instance over `crm` with `authorization` and `scopes`, and an endpoint listing it.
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
