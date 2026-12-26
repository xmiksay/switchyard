//! The session API (roadmap Fáze 8): `POST /api/v1/agents/{agent}` starts a session (`202` +
//! `Location`, or `200` with it after its first turn within `wait`), its routes answer `404`
//! without the right — `read` shows it, `write` sends and stops, neither implies the other —, a
//! message is at most 32 KiB (`413`), ten wait at most (`429 session_busy`), the SSE stream is its
//! current run's, and the SPA's transcript is `/api/runs/{id}/output?stream=chat,input`.

use crate::agent_support::{self, session};

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode, header};
use serde_json::{Value, json};

#[tokio::test]
async fn the_bearer_api_starts_reads_and_writes_a_session() -> Result<()> {
    let w = agent_support::world().await?;
    let (_, token) = w
        .user_token(&[
            "member",
            "agent.chatty.call",
            "agent.chatty.read",
            "agent.chatty.write",
        ])
        .await?;
    let start = |wait: u64| {
        let w = &w;
        let token = token.clone();
        async move {
            w.request(
                Method::POST,
                &format!("/api/v1/agents/chatty?wait={wait}"),
                Some(&token),
                None,
                Some(json!({"vars": {"scenario": "turn"}})),
            )
            .await
        }
    };
    // Waiting: the session after its first turn.
    let (status, _, body) = start(20).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: Value = serde_json::from_str(&body)?;
    assert_eq!(v["status"], json!("waiting_input"), "{v:#}");
    assert_eq!(v["turns"], json!(1));
    assert_eq!(v["can_write"], json!(true));
    let id = v["session_id"].as_str().context("session_id")?.to_owned();
    // Not waiting: `202` and where to find it.
    let (status, headers, body) = start(0).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let other: Value = serde_json::from_str(&body)?;
    let location = headers
        .get(header::LOCATION)
        .and_then(|l| l.to_str().ok())
        .unwrap_or_default();
    assert_eq!(
        location,
        format!(
            "/api/v1/agents/chatty/sessions/{}",
            other["session_id"].as_str().unwrap_or("")
        ),
    );

    let path = format!("/api/v1/agents/chatty/sessions/{id}");
    let (status, sent) = w
        .json(
            Method::POST,
            &format!("{path}/messages"),
            Some(&token),
            None,
            Some(json!({"text": "next"})),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{sent:?}");
    session::wait(&w, &id, session::turns(2)).await?;
    let (status, v) = w.json(Method::GET, &path, Some(&token), None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(v["messages"].as_array().map(Vec::len), Some(2));
    let (status, stopped) = w
        .json(
            Method::POST,
            &format!("{path}/stop"),
            Some(&token),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{stopped:?}");
    let v = session::wait(&w, &id, session::ended).await?;
    assert_eq!(v["ended_by"], json!("stop"));
    // The SSE stream is the current run's (ended: its `done` at once).
    let (status, headers, body) = w
        .request(
            Method::GET,
            &format!("{path}/events"),
            Some(&token),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        headers
            .get(header::CONTENT_TYPE)
            .and_then(|c| c.to_str().ok())
            .is_some_and(|c| c.starts_with("text/event-stream"))
    );
    assert!(body.contains("event: done"), "{body}");
    // The transcript the SPA reads.
    let (status, lines) = w
        .json(
            Method::GET,
            &format!("/api/runs/{id}/output?stream=chat,input"),
            None,
            Some(&w.admin_cookie),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let streams: Vec<&str> = lines
        .as_array()
        .context("lines")?
        .iter()
        .filter_map(|l| l["stream"].as_str())
        .collect();
    assert!(
        streams.iter().all(|s| matches!(*s, "chat" | "input")),
        "{streams:?}"
    );
    assert!(streams.contains(&"input") && streams.contains(&"chat"));
    w.state
        .runs
        .cancel(other["run_id"].as_str().unwrap_or("").parse()?);
    w.db.teardown().await
}

#[tokio::test]
async fn read_and_write_are_separate_rights() -> Result<()> {
    let w = agent_support::world().await?;
    let id = session::start(&w, &w.admin_cookie, "turn", "").await?;
    session::wait(&w, &id, session::turns(1)).await?;
    let (_, nobody) = w.cookie(&["member", "agent.chatty.call"]).await?;
    let (_, reader) = w.cookie(&["member", "agent.chatty.read"]).await?;
    let (_, writer) = w.cookie(&["member", "agent.chatty.write"]).await?;
    let (_, other) = w.cookie(&["member", "agent.reviewer.write"]).await?;

    assert_eq!(
        session::get(&w, &nobody, &id).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        session::send(&w, &nobody, &id, "x").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        session::stop(&w, &nobody, &id).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        session::send(&w, &other, &id, "x").await.0,
        StatusCode::NOT_FOUND
    );
    let (status, v) = session::get(&w, &reader, &id).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(v["can_write"], json!(false));
    assert_eq!(
        session::send(&w, &reader, &id, "x").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        session::get(&w, &writer, &id).await.0,
        StatusCode::NOT_FOUND
    );
    let list = |cookie: String| {
        let w = &w;
        async move {
            w.json(
                Method::GET,
                "/api/agents/chatty/sessions",
                None,
                Some(&cookie),
                None,
            )
            .await
            .0
        }
    };
    assert_eq!(list(reader.clone()).await, StatusCode::OK);
    assert_eq!(list(writer.clone()).await, StatusCode::NOT_FOUND);
    // A bearer of a restricted token writes nothing.
    let (_, restricted) = w.restricted_token(&["member", "admin"], &["cmds"]).await?;
    let (status, _) = w
        .json(
            Method::POST,
            &format!("/api/v1/agents/chatty/sessions/{id}/messages"),
            Some(&restricted),
            None,
            Some(json!({"text": "x"})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Writing without reading works: too big, then fine.
    let big = "x".repeat(32 * 1024 + 1);
    let (status, body) = session::send(&w, &writer, &id, &big).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{body:?}");
    let (status, body) = session::send(&w, &writer, &id, "fine").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body:?}");
    session::wait(&w, &id, session::turns(2)).await?;
    assert_eq!(
        session::stop(&w, &writer, &id).await.0,
        StatusCode::ACCEPTED
    );
    session::wait(&w, &id, session::ended).await?;
    w.db.teardown().await
}

#[tokio::test]
async fn at_most_ten_messages_wait() -> Result<()> {
    let w = agent_support::world().await?;
    let id = session::start(&w, &w.admin_cookie, "slow", "").await?;
    for i in 0..10 {
        let (status, body) = session::send(&w, &w.admin_cookie, &id, &format!("m{i}")).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{i}: {body:?}");
        assert_eq!(body["continued"], json!(false));
    }
    let (status, body) = session::send(&w, &w.admin_cookie, &id, "one too many").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body:?}");
    assert_eq!(body["error"], json!("session_busy"));
    let (_, v) = session::get(&w, &w.admin_cookie, &id).await;
    assert_eq!(v["phase"], json!("starting"), "{v:#}");
    session::stop(&w, &w.admin_cookie, &id).await;
    session::wait(&w, &id, session::ended).await?;
    w.db.teardown().await
}

#[tokio::test]
async fn a_caller_who_may_only_start_gets_the_session_id() -> Result<()> {
    let w = agent_support::world().await?;
    let (_, token) = w.user_token(&["member", "agent.chatty.call"]).await?;
    let (status, headers, body) = w
        .request(
            Method::POST,
            "/api/v1/agents/chatty?wait=5",
            Some(&token),
            None,
            Some(json!({"vars": {"scenario": "turn"}})),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let v: Value = serde_json::from_str(&body)?;
    let id = v["session_id"].as_str().context("session_id")?.to_owned();
    let location = headers
        .get(header::LOCATION)
        .and_then(|l| l.to_str().ok())
        .unwrap_or_default();
    assert_eq!(location, format!("/api/v1/agents/chatty/sessions/{id}"));
    session::stop(&w, &w.admin_cookie, &id).await;
    session::wait(&w, &id, session::ended).await?;
    w.db.teardown().await
}
