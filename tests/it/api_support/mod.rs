//! Shared harness for the admin JSON API integration tests (`tests/api.rs`, `tests/api_write.rs`,
//! `tests/api_test_run.rs`). Lives in a subdirectory (`api_support/mod.rs`, not `api_support.rs`)
//! purely so cargo's `tests/*.rs` auto-discovery doesn't try to run it as its own test binary —
//! the same trick `tests/common/` and `tests/fixture/` already use.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

use switchyard::config::Config;
use switchyard::resolve::PlanCache;
use switchyard::server::auth::{SESSION_COOKIE_NAME, create_session};
use switchyard::server::{AppState, build_router};
use switchyard::store::{NewUser, Stores};

use super::common::ScratchDb;
use super::fixture::harness::loopback_pool;
use switchyard::model::Scope;

/// Everything a test needs: the scratch db (kept alive so post-request store assertions and
/// `teardown` both still work), the built router, and two ways in — a session cookie (which,
/// per Decision 1, can read and write everything — there is no separate "admin" tier any more)
/// and a service token (I5's sharpest edge: even this must be refused on a write route — a
/// bearer token is structurally unable to reach `server::api` at all, regardless of which
/// token; there is only one kind now that `service_tokens.scopes` is gone).
pub struct Harness {
    pub db: ScratchDb,
    pub stores: Stores,
    pub router: Router,
    pub admin_cookie: String,
    pub admin_id: uuid::Uuid,
    pub mcp_token: String,
    /// The router's state, for what a test drives beside HTTP (e.g. `state.hub`).
    pub state: AppState,
}

impl Harness {
    /// The admin's personal scope — where a create without `scope` lands.
    pub fn admin_scope(&self) -> switchyard::model::Scope {
        Scope::User(self.admin_id)
    }

    /// A session cookie for a fresh user holding exactly `perms`.
    pub async fn cookie_for(&self, perms: &[&str]) -> Result<(uuid::Uuid, String)> {
        let id = self.db.create_user_with(perms).await?;
        Ok((id, self.db.session_cookie(id).await?))
    }
}

pub async fn setup() -> Result<Harness> {
    setup_with(&[]).await
}

/// [`setup`] with extra environment for its `Config` (e.g. `SY_RETENTION_DAYS`).
pub async fn setup_with(env: &[(&str, &str)]) -> Result<Harness> {
    let db = ScratchDb::create().await?;
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());

    let admin = stores
        .user()
        .create(NewUser {
            email: "api-test-admin@example.com".to_owned(),
            password: switchyard::secret::Secret::for_tests("correct horse battery staple"),
            perms: vec!["member".to_owned(), "admin".to_owned()],
        })
        .await?;
    let cookie_value = create_session(&db.conn, admin.id, None, Duration::from_secs(3600)).await?;
    let admin_cookie = format!("{SESSION_COOKIE_NAME}={cookie_value}");

    let token_owner = stores
        .user()
        .create(NewUser {
            email: "api-test-token-owner@example.com".to_owned(),
            password: switchyard::secret::Secret::for_tests("correct horse battery staple"),
            perms: vec!["member".to_owned()],
        })
        .await?;
    let mcp_minted = stores
        .service_token()
        .mint(
            token_owner.id,
            "api test mcp token".to_owned(),
            None,
            Default::default(),
            false,
        )
        .await?;

    let cfg = Config::from_lookup(|k| match k {
        "DATABASE_URL" => Some("postgres://unused/unused".to_owned()),
        "SY_SECRET_KEYS" => Some(switchyard::secret::TEST_SECRET_KEYS.to_owned()),
        "SY_ALLOW_LOOPBACK_UPSTREAM" => Some("1".to_owned()),
        // The harness users are password accounts, inert with password login off.
        "SY_PASSWORD_LOGIN" => Some("true".to_owned()),
        _ => env
            .iter()
            .find(|(name, _)| *name == k)
            .map(|(_, v)| (*v).to_owned()),
    })?;
    let state = AppState::new(
        db.conn.clone(),
        Arc::new(cfg),
        Arc::new(loopback_pool()),
        Arc::new(PlanCache::new()),
    )?;
    let router = build_router(state.clone());

    Ok(Harness {
        db,
        stores,
        router,
        admin_cookie,
        admin_id: admin.id,
        mcp_token: mcp_minted.plaintext,
        state,
    })
}

async fn request(
    router: &Router,
    method: Method,
    path: &str,
    cookie: Option<&str>,
    bearer: Option<&str>,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(path);
    if let Some(c) = cookie {
        builder = builder.header(header::COOKIE, c);
    }
    if let Some(t) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let bytes = match body {
        Some(v) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            serde_json::to_vec(v).expect("serializing request body")
        }
        None => Vec::new(),
    };
    let request = builder
        .body(Body::from(bytes))
        .expect("building a valid request");
    let response = router
        .clone()
        .oneshot(request)
        .await
        .expect("router call succeeds");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("reading the response body")
        .to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        // The `Caller` extractor's own rejection (`server::identity`) is a plain
        // `(StatusCode, &'static str)`, not JSON — every route this module actually reaches
        // returns JSON, but a request that never gets that far (no session cookie, a bad one)
        // doesn't. Falling back to a string keeps this helper usable for both.
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    };
    (status, value)
}

/// A request authenticated as the admin session — the only caller every route in this module
/// accepts.
pub async fn admin(
    h: &Harness,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    request(
        &h.router,
        method,
        path,
        Some(&h.admin_cookie),
        None,
        body.as_ref(),
    )
    .await
}

/// A request authenticated as a bearer service token — used only to prove one never reaches a
/// route in this module, whatever its scope.
pub async fn bearer(
    h: &Harness,
    method: Method,
    path: &str,
    token: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    request(&h.router, method, path, None, Some(token), body.as_ref()).await
}

/// A request with an arbitrary session cookie.
pub async fn as_cookie(
    h: &Harness,
    cookie: &str,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    request(&h.router, method, path, Some(cookie), None, body.as_ref()).await
}

/// A request authenticated as some other session (`Harness::cookie_for`).
pub async fn with_cookie(
    h: &Harness,
    cookie: &str,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    request(&h.router, method, path, Some(cookie), None, body.as_ref()).await
}

/// Approves every open change set through the approval screen's own routes, as the admin — the
/// space changes only through drafts an approver approves in the UI (roadmap 2c).
pub async fn approve_all(h: &Harness) {
    let (status, sets) = admin(h, Method::GET, "/api/changes?limit=500", None).await;
    assert_eq!(status, StatusCode::OK, "listing changes: {sets:?}");
    for set in sets["items"].as_array().cloned().unwrap_or_default() {
        let version = set["entries"][0]["version_id"]
            .as_str()
            .expect("a change set has a version")
            .to_owned();
        let (status, resp) = admin(
            h,
            Method::POST,
            &format!("/api/changes/{version}/approve"),
            Some(serde_json::json!({"set_hash": set["set_hash"]})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "approving: {resp:?}");
    }
}
