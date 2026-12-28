//! Who reads and writes a session (roadmap Fáze 8, Rozhodnutí 8): `read` shows it, `write` sends,
//! stops and shows it — its state, messages and its own runs' transcript, never the agent's list
//! or other runs —, and a draft's session takes messages only from the one who started it.

use crate::agent_support::{self, session};

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use serde_json::json;

#[tokio::test]
async fn write_implies_reading_the_session_but_not_the_reverse() -> Result<()> {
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
    let (status, v) = session::get(&w, &writer, &id).await;
    assert_eq!(status, StatusCode::OK, "{v:?}");
    assert_eq!(v["can_write"], json!(true));
    let (status, lines) = w
        .json(
            Method::GET,
            &format!("/api/runs/{id}/output?stream=chat,input"),
            None,
            Some(&writer),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "the writer reads the transcript");
    assert!(!lines.as_array().context("lines")?.is_empty());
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

    // A writer of another agent reads nothing of this one.
    assert_eq!(session::get(&w, &other, &id).await.0, StatusCode::NOT_FOUND);
    // The writer's bearer token reads it over `/api/v1` too.
    let (_, writer_token) = w.user_token(&["member", "agent.chatty.write"]).await?;
    let (status, _) = w
        .json(
            Method::GET,
            &format!("/api/v1/agents/chatty/sessions/{id}"),
            Some(&writer_token),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = w
        .json(
            Method::GET,
            &format!("/api/v1/runs/{id}"),
            Some(&writer_token),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "the session's own run");

    // Writing: too big, then fine. Into the session once its idle timeout ended it, so the
    // message deterministically continues it: sent into the live one, it could land just as the
    // runner's idle clock closes stdin, and then it waits for the next message (Rozhodnutí 8).
    let big = "x".repeat(32 * 1024 + 1);
    let (status, body) = session::send(&w, &writer, &id, &big).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{body:?}");
    let v = session::wait(&w, &id, session::ended).await?;
    assert_eq!(v["ended_by"], json!("idle"), "{v:#}");
    let (status, body) = session::send(&w, &writer, &id, "fine").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body:?}");
    assert_eq!(body["continued"], json!(true), "{body:?}");
    session::wait(&w, &id, session::turns(2)).await?;
    assert_eq!(
        session::stop(&w, &writer, &id).await.0,
        StatusCode::ACCEPTED
    );
    session::wait(&w, &id, session::ended).await?;
    w.db.teardown().await
}

#[tokio::test]
async fn only_its_starter_writes_into_a_draft_session() -> Result<()> {
    use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

    let w = agent_support::world().await?;
    let (_, writer) = w.cookie(&["member", "agent.chatty.write"]).await?;
    let (_, admin) = w.cookie(&["member", "admin"]).await?;
    let id = session::start(&w, &w.admin_cookie, "turn", "").await?;
    // A test run of a pending version: what a draft's session looks like. Marked while its
    // first turn runs, so the starter's message is queued before the idle timeout can end it.
    w.db.conn
        .execute(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE agent_sessions SET draft = true WHERE id = $1",
            [id.parse::<uuid::Uuid>()?.into()],
        ))
        .await?;
    for other in [&writer, &admin] {
        let (status, body) = session::send(&w, other, &id, "not yours").await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body:?}");
        assert_eq!(body, json!({"error": "not_found"}));
    }
    let (status, body) = session::send(&w, &w.admin_cookie, &id, "mine").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body:?}");
    let v = session::wait(&w, &id, session::turns(2)).await?;
    assert_eq!(v["messages"].as_array().map(Vec::len), Some(2), "{v:#}");
    session::stop(&w, &w.admin_cookie, &id).await;
    session::wait(&w, &id, session::ended).await?;
    w.db.teardown().await
}
