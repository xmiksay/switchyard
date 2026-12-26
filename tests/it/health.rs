//! `/healthz` (no credential: database and leader lock) and `/metrics` (only with
//! `SY_METRICS_TOKEN`, bearer compared in constant time) — roadmap Fáze H.

use crate::common::ScratchDb;

use std::sync::Arc;

use anyhow::Result;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use switchyard::config::Config;
use switchyard::db::{LEADER_LOCK_KEY, Leader};
use switchyard::server::{AppState, build_router};
use tower::ServiceExt;

async fn get(state: &AppState, path: &str, bearer: Option<&str>) -> Result<(StatusCode, String)> {
    let mut req = Request::get(path);
    if let Some(b) = bearer {
        req = req.header("authorization", format!("Bearer {b}"));
    }
    let resp = build_router(state.clone())
        .oneshot(req.body(Body::empty())?)
        .await?;
    let status = resp.status();
    let body = resp.into_body().collect().await?.to_bytes();
    Ok((status, String::from_utf8_lossy(&body).into_owned()))
}

#[tokio::test]
async fn healthz_needs_no_credential_and_reports_a_lost_leader_lock() -> Result<()> {
    let db = ScratchDb::create().await?;
    let leader = Arc::new(Leader::try_acquire(&db.url).await?.expect("a free lock"));
    let state = db.app_state(Config::for_tests()).with_leader(leader);
    let (status, body) = get(&state, "/healthz", None).await?;
    assert_eq!(status, StatusCode::OK, "{body}");

    db.conn
        .execute(Statement::from_string(
            DatabaseBackend::Postgres,
            format!(
                "SELECT pg_terminate_backend(pid) FROM pg_locks \
                 WHERE locktype = 'advisory' AND objid = {} AND pid <> pg_backend_pid() \
                 AND database = (SELECT oid FROM pg_database WHERE datname = current_database())",
                LEADER_LOCK_KEY & 0xffff_ffff
            ),
        ))
        .await?;
    let (status, body) = get(&state, "/healthz", None).await?;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(body.contains("\"leader\":false"), "{body}");
    drop(state);
    db.teardown().await
}

#[tokio::test]
async fn metrics_only_with_the_token() -> Result<()> {
    let db = ScratchDb::create().await?;
    let off = db.app_state(Config::for_tests());
    assert_eq!(get(&off, "/metrics", None).await?.0, StatusCode::NOT_FOUND);

    let mut cfg = Config::for_tests();
    cfg.metrics_token = Some(switchyard::secret::Secret::for_tests("scrape-me"));
    let on = db.app_state(cfg);
    assert_eq!(
        get(&on, "/metrics", None).await?.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        get(&on, "/metrics", Some("scrape-you")).await?.0,
        StatusCode::UNAUTHORIZED
    );
    let (status, text) = get(&on, "/metrics", Some("scrape-me")).await?;
    assert_eq!(status, StatusCode::OK);
    for name in [
        "switchyard_build_info",
        "switchyard_leader 1",
        "switchyard_runs_active{status=\"running\"} 0",
        "switchyard_hook_deliveries_pending 0",
        "switchyard_runners_connected 0",
        "switchyard_runner_queue 0",
        "switchyard_sweep_errors_total{sweep=\"retention\"}",
    ] {
        assert!(text.contains(name), "{name} missing from:\n{text}");
    }
    db.teardown().await
}
