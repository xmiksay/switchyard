//! A message caught by the idle timeout (roadmap Fáze 8, Rozhodnutí 8): sent just as the runner
//! closed the session's stdin, it is taken (`202 continued: false`) and handed to a process that
//! no longer reads; settling the session queues it again and the server continues the session for
//! it — answered without a second message. The fake CLI's `linger:` holds the process between
//! EOF and its exit, so the window is deterministic. Not continued for: an author who may no
//! longer write, a definition that changed, an end other than the idle timeout — the message stays
//! queued and visible, for the session's next message.

use crate::agent_support::{self, session};
use crate::common::versions;

use anyhow::{Context, Result};
use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::nested_support::World;

/// Starts a lingering `chatty` session, waits until its stdin closed after turn 1 and sends
/// `text` as `cookie` into the window; the session's id and the message's id.
async fn caught(
    w: &World,
    linger: &session::Linger,
    cookie: &str,
    text: &str,
) -> Result<(String, Value)> {
    let id = session::start(w, &w.admin_cookie, "turn", &linger.arg()).await?;
    session::wait(w, &id, session::turns(1)).await?;
    linger.closed().await?;
    let (status, sent) = session::send(w, cookie, &id, text).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{sent:?}");
    assert_eq!(sent["continued"], json!(false), "{sent:?}");
    assert_eq!(sent["run_id"], json!(id), "the live run took it");
    session::delivered(w, &id, &sent["message_id"]).await?;
    Ok((id, sent["message_id"].clone()))
}

fn message<'a>(v: &'a Value, message_id: &Value) -> Result<&'a Value> {
    v["messages"]
        .as_array()
        .and_then(|ms| ms.iter().find(|m| &m["message_id"] == message_id))
        .context("the message")
}

fn runs(v: &Value) -> usize {
    v["runs"].as_array().map_or(0, Vec::len)
}

/// The session ended with only its first run and `message_id` waiting, undelivered.
async fn left_queued(w: &World, id: &str, message_id: &Value) -> Result<Value> {
    session::run_gone(w, id).await?;
    let (_, v) = session::get(w, &w.admin_cookie, id).await;
    assert_eq!(v["phase"], json!("ended"), "{v:#}");
    assert_eq!(runs(&v), 1, "not continued: {v:#}");
    let m = message(&v, message_id)?;
    assert!(m["delivered_at"].is_null(), "queued again: {m:#}");
    assert!(m["answered_turn"].is_null(), "{m:#}");
    Ok(v)
}

#[tokio::test]
async fn a_message_caught_by_the_idle_timeout_is_answered_without_another() -> Result<()> {
    let w = agent_support::world().await?;
    let linger = session::Linger::new();
    let (id, mid) = caught(&w, &linger, &w.admin_cookie, "late scenario:turn").await?;
    linger.release()?;
    let v = session::wait(&w, &id, |v| v["turns"].as_i64() >= Some(2)).await?;
    let all = v["runs"].as_array().context("runs")?.clone();
    assert_eq!(all.len(), 2, "{v:#}");
    assert_ne!(all[1], json!(id));
    let m = message(&v, &mid)?;
    assert_eq!(m["answered_turn"], json!(2), "{m:#}");
    assert_eq!(m["run_id"], all[1], "the continuation answered it: {m:#}");
    // The continuation ends by its own idle timeout, with nothing left to continue for.
    let next = all[1].as_str().context("run id")?.to_owned();
    session::wait(&w, &id, |v| {
        session::ended(v) && v["current_run_id"] == json!(next)
    })
    .await?;
    session::run_gone(&w, &next).await?;
    let (_, v) = session::get(&w, &w.admin_cookie, &id).await;
    assert_eq!((v["turns"].clone(), runs(&v)), (json!(2), 2), "{v:#}");
    assert_eq!(v["ended_by"], json!("idle"));
    let run = session::run(&w, &next).await?;
    assert_eq!(run["channel"], json!("http"), "{run:#}");
    w.db.teardown().await
}

#[tokio::test]
async fn an_author_who_may_no_longer_write_is_not_continued_for() -> Result<()> {
    let w = agent_support::world().await?;
    let (writer_id, writer) = w.cookie(&["member", "agent.chatty.write"]).await?;
    let linger = session::Linger::new();
    let (id, mid) = caught(&w, &linger, &writer, "late scenario:turn").await?;
    w.stores
        .user()
        .set_permissions(writer_id, &["member".to_owned()])
        .await?;
    linger.release()?;
    left_queued(&w, &id, &mid).await?;
    // As before: the next message continues the session and both are answered, oldest first.
    let (status, sent) = session::send(&w, &w.admin_cookie, &id, "next scenario:turn").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{sent:?}");
    assert_eq!(sent["continued"], json!(true), "{sent:?}");
    let v = session::wait(&w, &id, |v| v["turns"].as_i64() >= Some(3)).await?;
    assert_eq!(message(&v, &mid)?["answered_turn"], json!(2), "{v:#}");
    assert_eq!(message(&v, &sent["message_id"])?["answered_turn"], json!(3));
    w.db.teardown().await
}

#[tokio::test]
async fn a_changed_definition_leaves_the_message_queued() -> Result<()> {
    let w = agent_support::world().await?;
    let linger = session::Linger::new();
    let (id, mid) = caught(&w, &linger, &w.admin_cookie, "late scenario:turn").await?;
    let mut changed = session::chatty();
    changed.description = Some("Chats differently".into());
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::agent("chatty", &changed)],
    )
    .await?;
    linger.release()?;
    let v = left_queued(&w, &id, &mid).await?;
    assert_eq!(v["ended_by"], json!("idle"), "{v:#}");
    assert!(
        v["resumable_until"].is_string(),
        "the claim was undone: {v:#}"
    );
    w.db.teardown().await
}

#[tokio::test]
async fn a_stop_is_not_continued_for() -> Result<()> {
    let w = agent_support::world().await?;
    let linger = session::Linger::new();
    let (id, _) = caught(&w, &linger, &w.admin_cookie, "late scenario:turn").await?;
    let (status, _) = session::stop(&w, &w.admin_cookie, &id).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    session::run_gone(&w, &id).await?;
    let (_, v) = session::get(&w, &w.admin_cookie, &id).await;
    assert_eq!(
        (v["phase"].clone(), v["ended_by"].clone()),
        (json!("ended"), json!("stop")),
        "{v:#}"
    );
    assert_eq!(runs(&v), 1, "{v:#}");
    w.db.teardown().await
}
