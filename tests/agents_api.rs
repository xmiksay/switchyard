//! `POST /api/v1/agents/{agent}` (roadmap Fáze 7): `200` with the result or `202` + `Location`;
//! the same `404` for a missing agent and one the caller may not start; the run read only with
//! `agent.<slug>.read`; `max_concurrent` (`409 agent_busy`) and the daily budget (`429`) refused
//! before any run exists. Skipped without `TEST_DATABASE_URL`.

mod agent_support;
mod command_support;
mod common;
mod fixture;
mod nested_support;
mod trigger_support;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use common::versions;

async fn start(
    w: &nested_support::World,
    token: &str,
    agent: &str,
    scenario: &str,
    wait: u64,
) -> (StatusCode, Value) {
    w.json(
        Method::POST,
        &format!("/api/v1/agents/{agent}?wait={wait}"),
        Some(token),
        None,
        Some(json!({"vars": {"scenario": scenario}})),
    )
    .await
}

#[tokio::test]
async fn call_and_read_are_separate_claims() -> Result<()> {
    let Some(w) = agent_support::world().await? else {
        return Ok(());
    };
    let (_, caller) = w.user_token(&["member", "agent.reviewer.call"]).await?;
    let (_, reader) = w.user_token(&["member", "agent.reviewer.read"]).await?;
    let (_, both) = w
        .user_token(&["member", "agent.reviewer.call", "agent.reviewer.read"])
        .await?;

    let (status, body) = start(&w, &caller, "reviewer", "success", 30).await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert_eq!(body["value"], json!({"verdict": "approve", "findings": []}));
    let run = body["run_id"].as_str().unwrap_or_default().to_owned();
    let path = format!("/api/v1/runs/{run}");
    let (status, _) = w.json(Method::GET, &path, Some(&caller), None, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "starting is not reading");
    let (status, _) = w.json(Method::GET, &path, Some(&reader), None, None).await;
    assert_eq!(status, StatusCode::OK);

    let (missing, a) = start(&w, &reader, "nope", "success", 1).await;
    let (denied, b) = start(&w, &reader, "reviewer", "success", 1).await;
    assert_eq!(
        (missing, denied),
        (StatusCode::NOT_FOUND, StatusCode::NOT_FOUND)
    );
    assert_eq!(a, b, "a refusal looks exactly like a missing agent");
    for claims in [&["member", "admin"][..], &["member", "agent.reviewer.call"]] {
        let (_, restricted) = w.restricted_token(claims, &["cmds"]).await?;
        let (status, body) = start(&w, &restricted, "reviewer", "success", 1).await;
        assert_eq!(
            (status, body),
            (StatusCode::NOT_FOUND, a.clone()),
            "a token restricted to endpoints starts no agent: {claims:?}"
        );
    }

    let (status, headers, response) = w
        .request(
            Method::POST,
            "/api/v1/agents/reviewer?wait=0",
            Some(&both),
            None,
            Some(json!({"vars": {"scenario": "timeout"}})),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{response:?}");
    assert!(headers.get("location").is_some());
    w.db.teardown().await
}

#[tokio::test]
async fn limits_refuse_before_a_run_exists() -> Result<()> {
    let Some(w) = agent_support::world().await? else {
        return Ok(());
    };
    let mut spec = agent_support::reviewer();
    spec.max_concurrent = Some(1);
    spec.daily_budget_usd = Some(1.2);
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::agent("reviewer", &spec)],
    )
    .await?;
    let (_, token) = w.user_token(&["member", "approver"]).await?;

    let (status, _) = start(&w, &token, "reviewer", "timeout", 0).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let (status, body) = start(&w, &token, "reviewer", "success", 0).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body:?}");
    assert_eq!(body["error"], json!("agent_busy"));
    // Wait for the slow one to end (timed out), then spend 0.5 of the 1.2 a day.
    tokio::time::sleep(std::time::Duration::from_secs(12)).await;
    let (status, body) = start(&w, &token, "reviewer", "over_budget", 30).await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    let (status, body) = start(&w, &token, "reviewer", "success", 0).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body:?}");
    assert_eq!(body["error"], json!("daily_budget_exceeded"));
    w.db.teardown().await
}
