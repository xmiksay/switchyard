//! Who writes into a session (roadmap Fáze 8, Rozhodnutí 8): a draft's session takes messages
//! only from the one who started it.

use crate::agent_support::{self, session};

use anyhow::Result;
use axum::http::StatusCode;
use serde_json::json;

#[tokio::test]
async fn only_its_starter_writes_into_a_draft_session() -> Result<()> {
    use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

    let w = agent_support::world().await?;
    let id = session::start(&w, &w.admin_cookie, "turn", "").await?;
    session::wait(&w, &id, session::turns(1)).await?;
    // A test run of a pending version: what a draft's session looks like.
    w.db.conn
        .execute(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE agent_sessions SET draft = true WHERE id = $1",
            [id.parse::<uuid::Uuid>()?.into()],
        ))
        .await?;
    let (_, writer) = w.cookie(&["member", "agent.chatty.write"]).await?;
    let (_, admin) = w.cookie(&["member", "admin"]).await?;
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
