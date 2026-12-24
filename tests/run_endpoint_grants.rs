//! A credential restricted to some endpoints (identity §2, RFC 8707) reads and cancels only
//! runs of those endpoints on `/api/v1`, `admin` included. Skipped without `TEST_DATABASE_URL`.

mod common;
mod fixture;
mod nested_support;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::json;

use fixture::Behavior;
use nested_support::world;

#[tokio::test]
async fn an_endpoint_restricted_token_reads_and_cancels_only_runs_of_its_endpoints() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    w.fixture.set("/slow", Behavior::Hang);
    let (user, own_b) = w
        .user_token(&["member", "endpoint.a.call", "endpoint.b.call"])
        .await?;
    let (status, body) = w
        .json(
            Method::POST,
            "/api/v1/b/slow-item?wait=0",
            Some(&own_b),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body:?}");
    let id = body["run_id"].as_str().unwrap_or_default().to_owned();

    // An admin's token restricted to `a`, and the initiator's own token restricted to `a`.
    let (_, admin_a) = w.restricted_token(&["member", "admin"], &["a"]).await?;
    let own_a = w
        .stores
        .service_token()
        .mint(
            user,
            "a only".to_owned(),
            None,
            [nested_support::slug("a")].into(),
            false,
        )
        .await?
        .plaintext;
    for token in [&admin_a, &own_a] {
        for (method, path) in [
            (Method::GET, format!("/api/v1/runs/{id}")),
            (Method::GET, format!("/api/v1/runs/{id}/events")),
            (Method::POST, format!("/api/v1/runs/{id}/cancel")),
        ] {
            let (status, _, _) = w.request(method, &path, Some(token), None, None).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        }
    }
    let (_, run) = w
        .json(
            Method::GET,
            &format!("/api/v1/runs/{id}"),
            Some(&own_b),
            None,
            None,
        )
        .await;
    assert_eq!(
        run["status"],
        json!("running"),
        "the refused cancel did nothing"
    );

    // Within its grant the restricted admin still reads and cancels another user's run.
    let (status, body) = w
        .json(
            Method::POST,
            "/api/v1/a/slow-item?wait=0",
            Some(&own_b),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body:?}");
    let on_a = body["run_id"].as_str().unwrap_or_default().to_owned();
    let (status, _) = w
        .json(
            Method::POST,
            &format!("/api/v1/runs/{on_a}/cancel"),
            Some(&admin_a),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let run = w.wait_terminal(&admin_a, &on_a).await?;
    assert_eq!(run["status"], json!("cancelled"), "{run:?}");

    let (status, _) = w
        .json(
            Method::POST,
            &format!("/api/v1/runs/{id}/cancel"),
            Some(&own_b),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    w.wait_terminal(&own_b, &id).await?;
    w.db.teardown().await
}
