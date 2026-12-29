//! The SPA shell's CSP (#59): `index.html` carries a fresh `style-src` nonce per response, the
//! same one it injects as `<meta name="csp-nonce">` (CodeMirror's `<style>` uses it), never
//! `'unsafe-inline'`; every other response keeps the router's bare `default-src 'self'` CSP.

use crate::common::ScratchDb;

use anyhow::Result;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use switchyard::config::Config;
use switchyard::server::{AppState, build_router};
use tower::ServiceExt;

const BASE_CSP: &str = "default-src 'self'; base-uri 'self'; frame-ancestors 'none'";

async fn get(state: &AppState, path: &str) -> Result<(StatusCode, String, String, String)> {
    let resp = build_router(state.clone())
        .oneshot(Request::get(path).body(Body::empty())?)
        .await?;
    let header = |name| {
        resp.headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned()
    };
    let (csp, cache) = (
        header(header::CONTENT_SECURITY_POLICY),
        header(header::CACHE_CONTROL),
    );
    let status = resp.status();
    let body = resp.into_body().collect().await?.to_bytes();
    Ok((
        status,
        csp,
        cache,
        String::from_utf8_lossy(&body).into_owned(),
    ))
}

/// The nonce in `csp`'s `style-src`.
fn style_nonce(csp: &str) -> Option<&str> {
    let style = csp
        .split(';')
        .map(str::trim)
        .find(|d| d.starts_with("style-src "))?;
    style
        .split_whitespace()
        .find_map(|s| s.strip_prefix("'nonce-")?.strip_suffix('\''))
}

#[tokio::test]
async fn the_shell_carries_a_fresh_style_nonce_and_nothing_else_does() -> Result<()> {
    let db = ScratchDb::create().await?;
    let state = db.app_state(Config::for_tests());

    let mut seen = Vec::new();
    for path in ["/", "/some/client/route", "/index.html"] {
        let (status, csp, cache, body) = get(&state, path).await?;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(cache, "no-store, must-revalidate", "{path}");
        assert!(csp.starts_with(BASE_CSP), "{path}: {csp}");
        assert!(!csp.contains("unsafe"), "{path}: {csp}");
        let nonce = style_nonce(&csp).unwrap_or_else(|| panic!("{path}: no nonce in {csp}"));
        assert!(nonce.len() >= 22, "{path}: a short nonce {nonce}");
        // build.rs's placeholder (no `<head>`, no editor) carries no meta; a built SPA must.
        if body.contains("<head>") {
            assert!(
                body.contains(&format!("<meta name=\"csp-nonce\" content=\"{nonce}\" />")),
                "{path}: the page's nonce differs from the header's: {body}"
            );
        }
        seen.push(nonce.to_owned());
    }
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), 3, "a nonce was reused: {seen:?}");

    for path in [
        "/login",
        "/healthz",
        "/static/auth.css",
        "/api/does-not-exist",
    ] {
        let (_, csp, _, _) = get(&state, path).await?;
        assert_eq!(csp, BASE_CSP, "{path}");
    }
    drop(state);
    db.teardown().await
}
