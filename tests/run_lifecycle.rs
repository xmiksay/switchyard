//! Runs as a lifecycle (roadmap 2d): the watchdog, a restart, `user disable` reaching a running
//! run, and a child never outliving its parent. Skipped without `TEST_DATABASE_URL`.

mod common;
mod fixture;
mod nested_support;

use std::time::Duration;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use serde_json::json;

use switchyard::model::Scope;
use switchyard::server::runs_supervisor;
use switchyard::store::{NewRun, RunState, RunVisibility};

use fixture::Behavior;
use nested_support::world;

#[tokio::test]
async fn the_watchdog_ends_a_run_and_its_child_at_max_duration() -> Result<()> {
    let Some(w) = world(&[("SY_RUN_MAX_DURATION", "1")]).await? else {
        return Ok(());
    };
    w.fixture.set("/slow", Behavior::Hang);
    let (_, token) = w.user_token(&["member", "endpoint.a.call"]).await?;
    let (status, body) = w
        .json(
            Method::POST,
            "/api/v1/a/slow-item?wait=10",
            Some(&token),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert_eq!(body["status"], json!("timed_out"), "{body:?}");
    assert_eq!(body["outcome"], json!("timeout"));
    let runs = w.runs_of("a").await?;
    let parent = runs.first().context("the parent run on A is stored")?;
    assert!(parent.finished_at.is_some());
    // The child run on B shares the parent's deadline and never outlives it. Its row is ended
    // by the parent's stop, which may land just after the parent's response under load.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let child = loop {
        let child = w.runs_of("b").await?.into_iter().next();
        if let Some(c) = child.as_ref().filter(|c| c.finished_at.is_some()) {
            break c.clone();
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "no terminal child run on B within 5 s: {child:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(child.parent_run_id, Some(parent.id));
    assert_eq!(child.status, RunState::TimedOut);
    assert!(child.finished_at.is_some());
    w.db.teardown().await
}

#[tokio::test]
async fn a_restart_interrupts_what_was_left_running() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    let runs = w.stores.run();
    let id = runs
        .start(&NewRun::for_tests(Scope::Space, Some(w.admin_id), "a"))
        .await?;
    runs_supervisor::interrupt_leftovers(&runs).await;
    let (detail, _) = runs
        .get(&RunVisibility::All, id)
        .await?
        .expect("the run exists");
    assert_eq!(detail.summary.status, RunState::Interrupted);
    assert!(detail.summary.finished_at.is_some());
    w.db.teardown().await
}

#[tokio::test]
async fn disabling_the_initiator_cancels_their_running_run() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    w.fixture.set("/slow", Behavior::Hang);
    let (user, token) = w.user_token(&["member", "endpoint.a.call"]).await?;
    let (status, body) = w
        .json(
            Method::POST,
            "/api/v1/a/slow-item?wait=0",
            Some(&token),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let id: uuid::Uuid = body["run_id"].as_str().unwrap_or_default().parse()?;

    // `switchyard user disable` runs in the CLI process: only the database links the two.
    w.stores.user().set_disabled(user, true).await?;
    let runs = w.stores.run();
    assert_eq!(runs_supervisor::sweep_once(&runs, &w.state.runs).await, 1);
    let mut status = RunState::Running;
    for _ in 0..50 {
        let (detail, _) = runs.get(&RunVisibility::All, id).await?.expect("run");
        status = detail.summary.status;
        if status.is_terminal() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(status, RunState::Cancelled);
    w.db.teardown().await
}

#[tokio::test]
async fn a_call_in_flight_when_the_watchdog_fires_still_has_its_row() -> Result<()> {
    let Some(w) = world(&[("SY_RUN_MAX_DURATION", "1")]).await? else {
        return Ok(());
    };
    w.fixture.set("/slow", Behavior::Hang);
    let (_, token) = w.user_token(&["member", "endpoint.b.call"]).await?;
    let (status, body) = w
        .json(
            Method::POST,
            "/api/v1/b/slow-item?wait=10",
            Some(&token),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert_eq!(body["status"], json!("timed_out"), "{body:?}");
    let id: uuid::Uuid = body["run_id"].as_str().unwrap_or_default().parse()?;
    let (detail, calls) = w
        .stores
        .run()
        .get(&RunVisibility::All, id)
        .await?
        .expect("the run exists");
    assert_eq!(detail.summary.status, RunState::TimedOut);
    // The upstream saw the request: the audit trail says so, without an outcome.
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].api_call_slug.as_str(), "slow-item");
    assert_eq!(calls[0].status_code, None);
    assert!(
        calls[0]
            .error
            .as_deref()
            .is_some_and(|e| e.starts_with("timeout")),
        "{calls:?}"
    );
    w.db.teardown().await
}

#[tokio::test]
async fn revoking_a_space_token_cancels_its_running_run() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    w.fixture.set("/slow", Behavior::Hang);
    let (token_id, token) = w.space_token(&["a"]).await?;
    let (status, body) = w
        .json(
            Method::POST,
            "/api/v1/a/slow-item?wait=0",
            Some(&token),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body:?}");
    let id: uuid::Uuid = body["run_id"].as_str().unwrap_or_default().parse()?;

    // An admin revokes it from another process: only the database links the two.
    w.stores.service_token().revoke(token_id).await?;
    let runs = w.stores.run();
    assert_eq!(runs_supervisor::sweep_once(&runs, &w.state.runs).await, 1);
    let mut status = RunState::Running;
    for _ in 0..50 {
        let (detail, _) = runs.get(&RunVisibility::All, id).await?.expect("run");
        status = detail.summary.status;
        if status.is_terminal() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(status, RunState::Cancelled);
    w.db.teardown().await
}
