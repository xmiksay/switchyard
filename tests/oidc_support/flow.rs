//! Drives the OIDC login through the real router against [`super::idp::MockIdp`]: what
//! `login_as` does is exactly what a browser does — `/login/oidc/start`, the IdP, then
//! `/login/oidc/callback` with the flow cookie.
#![allow(dead_code)]

use std::sync::Arc;

use anyhow::Result;
use axum::Router;
use axum::http::{HeaderMap, header};

use switchyard::config::Config;
use switchyard::resolve::PlanCache;
use switchyard::server::AppState;
use switchyard::server::auth::SESSION_COOKIE_NAME;

use super::idp::{CLIENT_ID, MockIdp};
use super::wire;

pub const FLOW_COOKIE: &str = "sy_oidc_flow";
pub const CLIENT_SECRET: &str = "s3cr3t-value-that-must-never-leak";

pub fn state(idp: &MockIdp, conn: &sea_orm::DatabaseConnection) -> Result<AppState> {
    state_with(idp, conn, &[])
}

/// [`state`] with extra (or overriding) environment entries, e.g. `SY_OIDC_ALLOWED_CLIENTS`.
pub fn state_with(
    idp: &MockIdp,
    conn: &sea_orm::DatabaseConnection,
    extra: &[(&str, &str)],
) -> Result<AppState> {
    let extra: Vec<(String, String)> = extra
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    let cfg = Config::from_lookup(|k| {
        if let Some((_, v)) = extra.iter().find(|(name, _)| name == k) {
            return Some(v.clone());
        }
        match k {
            "DATABASE_URL" => Some("postgres://unused/unused".to_owned()),
            "SY_SECRET_KEYS" => Some(switchyard::secret::TEST_SECRET_KEYS.to_owned()),
            "SY_BASE_URL" => Some("http://test.local:8080".to_owned()),
            "SY_ALLOW_LOOPBACK_UPSTREAM" => Some("1".to_owned()),
            "SY_OIDC_ISSUER" => Some(idp.base_url.clone()),
            "SY_OIDC_CLIENT_ID" => Some(CLIENT_ID.to_owned()),
            "SY_OIDC_CLIENT_SECRET" => Some(CLIENT_SECRET.to_owned()),
            "SY_OIDC_EXTRA_SCOPES" => Some("api://switchyard/access".to_owned()),
            _ => None,
        }
    })?;
    Ok(AppState::new(
        conn.clone(),
        Arc::new(cfg),
        Arc::new(switchyard::http::UpstreamPool::new(
            Arc::new(switchyard::http::StaticDns::new()),
            switchyard::http::SsrfPolicy {
                allow_loopback: true,
            },
        )),
        Arc::new(PlanCache::new()),
    )?)
}

pub fn set_cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers.get_all(header::SET_COOKIE).iter().find_map(|v| {
        let s = v.to_str().ok()?;
        let (k, rest) = s.split_once('=')?;
        (k == name && !rest.starts_with(';'))
            .then(|| rest.split(';').next().unwrap_or("").to_owned())
    })
}

pub struct Start {
    pub state: String,
    pub nonce: String,
    pub code_challenge: String,
    pub scope: String,
    pub flow_cookie: String,
}

pub async fn start(router: &Router, next: &str) -> Start {
    let (status, headers, _) = wire::get(
        router,
        &format!("/login/oidc/start?next={}", wire::urlenc(next)),
        None,
    )
    .await;
    assert!(status.is_redirection(), "expected a redirect, got {status}");
    let url = url::Url::parse(&wire::location(&headers)).expect("authorize url");
    let pairs: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
    Start {
        state: pairs["state"].clone(),
        nonce: pairs["nonce"].clone(),
        code_challenge: pairs["code_challenge"].clone(),
        scope: pairs["scope"].clone(),
        flow_cookie: set_cookie_value(&headers, FLOW_COOKIE).expect("start sets the flow cookie"),
    }
}

/// The callback response's `(location, session cookie header value if any)`.
pub async fn callback(router: &Router, start: &Start, state: &str) -> (String, Option<String>) {
    let cookie = format!("{FLOW_COOKIE}={}", start.flow_cookie);
    let uri = format!(
        "/login/oidc/callback?code=fake-code&state={}",
        wire::urlenc(state)
    );
    let (status, headers, _) = wire::get(router, &uri, Some(&cookie)).await;
    assert!(status.is_redirection(), "expected a redirect, got {status}");
    let session = set_cookie_value(&headers, SESSION_COOKIE_NAME)
        .map(|v| format!("{SESSION_COOKIE_NAME}={v}"));
    (wire::location(&headers), session)
}

/// A full login as `sub` holding `perms`. `None` when the login was refused.
pub async fn login_as(router: &Router, idp: &MockIdp, sub: &str, perms: &[&str]) -> Option<String> {
    let s = start(router, "/").await;
    idp.expect_login(&s.code_challenge, &s.nonce);
    idp.set_identity(sub, &format!("{sub}@example.com"), perms);
    callback(router, &s, &s.state).await.1
}
