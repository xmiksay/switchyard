//! Roadmap 2d "Hotovo": the endpoint HTTP API — `wait` → `202` + `run_id`, the run and its SSE
//! stream, cancel, and the bearer-only rule. Skipped without `TEST_DATABASE_URL`.

mod common;
mod fixture;
mod nested_support;

use std::time::{Duration, Instant};

use anyhow::Result;
use axum::http::{Method, StatusCode, header};
use serde_json::json;

use fixture::Behavior;
use nested_support::world;

#[tokio::test]
async fn a_call_that_ends_in_time_is_a_200_and_every_refusal_is_the_same_404() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    let (_, token) = w.user_token(&["member", "endpoint.a.call"]).await?;
    let (status, body) = w
        .json(
            Method::POST,
            "/api/v1/a/fetch",
            Some(&token),
            None,
            Some(json!({"id": "1"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert_eq!(body["status"], json!("succeeded"));
    assert_eq!(body["outcome"], json!("ok"));
    assert_eq!(body["value"], json!({"id": "1", "title": "One"}));

    // A finished but failed run is still a 200: the outcome says how it went.
    let (status, body) = w
        .json(
            Method::POST,
            "/api/v1/a/fetch",
            Some(&token),
            None,
            Some(json!({})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert_eq!(body["status"], json!("failed"));

    for path in [
        "/api/v1/a/put-item",
        "/api/v1/a/nope",
        "/api/v1/b/fetch",
        "/api/v1/zz/fetch",
    ] {
        let (status, body) = w.json(Method::POST, path, Some(&token), None, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {body:?}");
        assert_eq!(body, json!({"error": "not_found"}), "{path}");
    }
    let (status, _, _) = w
        .request(
            Method::POST,
            "/api/v1/a/fetch",
            Some(&token),
            None,
            Some(json!([1])),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "arguments are a JSON object"
    );

    // Bearer only: no token, or the admin's session cookie, is a 401 with the challenge.
    let (status, headers, _) = w
        .request(Method::POST, "/api/v1/a/fetch", None, None, None)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(headers.get(header::WWW_AUTHENTICATE).is_some());
    let (status, _, _) = w
        .request(
            Method::POST,
            "/api/v1/a/fetch",
            None,
            Some(&w.admin_cookie),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    w.db.teardown().await
}

#[tokio::test]
async fn a_slow_run_answers_202_and_streams_call_and_done() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    let (_, token) = w.user_token(&["member", "endpoint.a.call"]).await?;
    let (status, headers, text) = w
        .request(
            Method::POST,
            "/api/v1/a/slow-item?wait=0",
            Some(&token),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{text}");
    let body: serde_json::Value = serde_json::from_str(&text)?;
    let id = body["run_id"].as_str().unwrap_or_default().to_owned();
    assert_eq!(body["status"], json!("running"));
    assert_eq!(
        headers.get(header::LOCATION).and_then(|v| v.to_str().ok()),
        Some(format!("/api/v1/runs/{id}").as_str())
    );
    let (_, run) = w
        .json(
            Method::GET,
            &format!("/api/v1/runs/{id}"),
            Some(&token),
            None,
            None,
        )
        .await;
    assert_eq!(run["status"], json!("running"), "{run:?}");

    // The stream: the child run, the call, then done — all of it, though it started late.
    let (status, _, stream) = w
        .request(
            Method::GET,
            &format!("/api/v1/runs/{id}/events"),
            Some(&token),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    for event in ["event: child", "event: call", "event: done"] {
        assert!(stream.contains(event), "{event} missing from {stream}");
    }
    let run = w.wait_terminal(&token, &id).await?;
    assert_eq!(run["status"], json!("succeeded"), "{run:?}");
    assert_eq!(run["children"].as_array().map(Vec::len), Some(1), "{run:?}");

    // A run that already ended answers `done` at once.
    let (_, _, again) = w
        .request(
            Method::GET,
            &format!("/api/v1/runs/{id}/events"),
            Some(&token),
            None,
            None,
        )
        .await;
    assert!(
        again.contains("event: done") && !again.contains("event: call"),
        "{again}"
    );

    // Another caller reads nothing of it.
    let (_, other) = w.user_token(&["member", "endpoint.a.call"]).await?;
    let (status, _) = w
        .json(
            Method::GET,
            &format!("/api/v1/runs/{id}"),
            Some(&other),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    w.db.teardown().await
}

#[tokio::test]
async fn wait_is_capped_by_the_server() -> Result<()> {
    let Some(w) = world(&[("SY_API_MAX_WAIT", "0")]).await? else {
        return Ok(());
    };
    let (_, token) = w.user_token(&["member", "endpoint.a.call"]).await?;
    let started = Instant::now();
    let (status, _) = w
        .json(
            Method::POST,
            "/api/v1/a/slow-item?wait=600",
            Some(&token),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "the cap applied"
    );
    w.db.teardown().await
}

#[tokio::test]
async fn the_initiator_cancels_a_run_and_nobody_else_does() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    w.fixture.set("/slow", Behavior::Hang);
    let (_, token) = w.user_token(&["member", "endpoint.a.call"]).await?;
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
    let id = body["run_id"].as_str().unwrap_or_default().to_owned();

    let (_, other) = w.user_token(&["member", "endpoint.a.call"]).await?;
    let (status, _) = w
        .json(
            Method::POST,
            &format!("/api/v1/runs/{id}/cancel"),
            Some(&other),
            None,
            None,
        )
        .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "someone else's run does not exist"
    );

    let (status, _) = w
        .json(
            Method::POST,
            &format!("/api/v1/runs/{id}/cancel"),
            Some(&token),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let run = w.wait_terminal(&token, &id).await?;
    assert_eq!(run["status"], json!("cancelled"), "{run:?}");
    assert!(run["finished_at"].is_string());
    // The child the parent left behind ended with it.
    let child = &w.runs_of("b").await?[0];
    assert_eq!(child.status, switchyard::store::RunState::Cancelled);
    w.db.teardown().await
}

#[tokio::test]
async fn a_child_runs_stream_shows_its_reviewer_nothing_of_the_parent() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    let (_, token) = w.user_token(&["member", "endpoint.a.call"]).await?;
    // Minted before the run starts: a user's password hash is slow enough on a loaded machine
    // for the child to end before the reviewer subscribes, and the stream to lose its `call`.
    let (_, review_b) = w.user_token(&["member", "endpoint.b.review"]).await?;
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
    let parent = body["run_id"].as_str().unwrap_or_default().to_owned();
    let mut child = None;
    for _ in 0..50 {
        child = w.runs_of("b").await?.first().map(|r| r.id);
        if child.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let child = child.ok_or_else(|| anyhow::anyhow!("the child run never started"))?;

    // O3: B's reviewer reads the child live, but none of A's run — not even its id.
    let (status, _, stream) = w
        .request(
            Method::GET,
            &format!("/api/v1/runs/{child}/events"),
            Some(&review_b),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(stream.contains("event: call"), "{stream}");
    assert!(!stream.contains("event: child"), "{stream}");
    assert!(!stream.contains(&parent), "the parent leaked into {stream}");
    assert_eq!(stream.matches("event: done").count(), 1, "{stream}");
    assert!(stream.contains(&child.to_string()), "{stream}");
    let (status, _, _) = w
        .request(
            Method::GET,
            &format!("/api/v1/runs/{parent}/events"),
            Some(&review_b),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    w.db.teardown().await
}
