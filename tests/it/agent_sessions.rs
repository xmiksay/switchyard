//! Session agents end to end against the fake `claude` (roadmap Fáze 8 "Hotovo"): a multi-turn
//! conversation that the idle timeout ends by itself (its transcript in order, each turn's cost
//! on the author of its message), Stop in the middle of a turn (the process group dies; the
//! continuation is a new run with a new run token, `--resume`, the same workspace), a crash in the
//! middle of a turn (the partial chat kept, the session continues) and a server restart
//! (`interrupted`, the session continues).

use crate::agent_support::{self, session};
use crate::exec_support;

use std::time::Duration;

use anyhow::{Context, Result};
use axum::http::StatusCode;
use serde_json::{Value, json};

fn kinds(items: &[Value]) -> Vec<String> {
    items
        .iter()
        .map(|i| i["kind"].as_str().unwrap_or("?").to_owned())
        .collect()
}

#[tokio::test]
async fn a_conversation_takes_turns_and_ends_idle() -> Result<()> {
    let w = agent_support::world().await?;
    let (bob, bob_cookie) = w
        .cookie(&["member", "agent.chatty.write", "agent.chatty.read"])
        .await?;
    let id = session::start(&w, &w.admin_cookie, "turn", "hello").await?;
    let v = session::wait(&w, &id, session::turns(1)).await?;
    assert_eq!(v["phase"], json!("waiting_input"), "{v:#}");
    assert!(v["idle_deadline_at"].is_string());

    let (status, sent) = session::send(&w, &bob_cookie, &id, "second question").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{sent:?}");
    assert_eq!(sent["continued"], json!(false));
    session::wait(&w, &id, session::turns(2)).await?;
    // Nobody writes: the runner closes stdin after 2 s, the CLI ends, the run succeeds.
    let v = session::wait(&w, &id, session::ended).await?;
    assert_eq!(v["ended_by"], json!("idle"), "{v:#}");
    assert_eq!(v["turns"], json!(2));
    assert!(v["resumable_until"].is_string(), "{v:#}");
    let run = session::run(&w, &id).await?;
    assert_eq!(run["status"], json!("succeeded"), "{run:#}");
    assert_eq!(run["output_redacted"]["ended_by"], json!("idle"));
    assert_eq!(run["output_redacted"]["turns"], json!(2));
    assert_eq!(run["output_redacted"]["last_text"], json!("Answer 2."));

    // Each turn's cost is its message author's.
    let messages = v["messages"].as_array().context("messages")?;
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["author"]["user_id"], json!(w.admin_id));
    assert_eq!(messages[1]["author"]["user_id"], json!(bob));
    for m in messages {
        assert!(
            (m["cost_usd"].as_f64().unwrap_or(0.0) - 0.01).abs() < 1e-9,
            "{m}"
        );
    }
    assert!((v["cost_usd"].as_f64().unwrap_or(0.0) - 0.02).abs() < 1e-9);
    let load = w.stores.run().agent_load(None, Some(bob), None).await?;
    assert!((load.spent_today - 0.01).abs() < 1e-9, "{load:?}");

    // The transcript: the opening message, turn 1, the second message, turn 2 — in order.
    let items = session::transcript(&w, &id).await?;
    let k = kinds(&items);
    let user = |seq: i64| {
        k.iter()
            .zip(&items)
            .position(|(k, i)| k == "user" && i["seq"] == json!(seq))
            .unwrap_or(usize::MAX)
    };
    let turn = |n: i64| {
        k.iter()
            .zip(&items)
            .position(|(k, i)| k == "turn" && i["turn"] == json!(n))
            .unwrap_or(usize::MAX)
    };
    assert!(
        user(0) < turn(1) && turn(1) < user(1) && user(1) < turn(2),
        "{k:?}"
    );
    assert!(k.contains(&"tool_use".to_owned()) && k.contains(&"system".to_owned()));
    let sub = items
        .iter()
        .filter(|i| i["parent_tool_use_id"].as_str() == Some("toolu_1a"))
        .count();
    assert_eq!(sub, 3, "the subagent's items carry its tool call");
    w.db.teardown().await
}

#[tokio::test]
async fn stop_mid_turn_then_continue_on_a_new_run() -> Result<()> {
    let w = agent_support::world().await?;
    let pidfile = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("fake-claude-{}.pid", uuid::Uuid::new_v4()));
    let extra = format!("pidfile:{}", pidfile.display());
    let id = session::start(&w, &w.admin_cookie, "slow", &extra).await?;
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while !pidfile.is_file() && std::time::Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let pid: i32 = std::fs::read_to_string(&pidfile)?.trim().parse()?;
    let (status, body) = session::stop(&w, &w.admin_cookie, &id).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body:?}");
    let v = session::wait(&w, &id, session::ended).await?;
    assert_eq!(v["ended_by"], json!("stop"), "{v:#}");
    assert_eq!(session::run(&w, &id).await?["status"], json!("cancelled"));
    assert!(
        exec_support::all_gone(&[pid], Duration::from_secs(5)).await,
        "the CLI's process group is dead"
    );
    let old_hash = token_hash(&w, &id).await?;
    assert_eq!(old_hash, None, "the run token died with its run");

    // A message continues it: a new run, `--resume`, the same workspace.
    let (status, sent) = session::send(&w, &w.admin_cookie, &id, "go on scenario:turn").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{sent:?}");
    assert_eq!(sent["continued"], json!(true));
    let next = sent["run_id"].as_str().context("run_id")?.to_owned();
    assert_ne!(next, id);
    let v = session::wait(&w, &id, session::turns(1)).await?;
    assert_eq!(v["current_run_id"], json!(next));
    assert_eq!(v["runs"], json!([id, next]));
    assert!(token_hash(&w, &next).await?.is_some(), "a fresh run token");
    let v = session::wait(&w, &id, session::ended).await?;
    assert_eq!(v["ended_by"], json!("idle"));
    let run = session::run(&w, &next).await?;
    let stderr = run["exec"]["stderr"].as_str().unwrap_or_default();
    assert!(stderr.contains(&format!("resumed:{id}")), "{stderr}");
    assert!(
        stderr.contains("message 1: go on scenario:turn"),
        "{stderr}"
    );
    let (session_cost, by_message) = costs(&w, &id).await?;
    assert!(session_cost > 0.0, "the continuation's turn cost something");
    assert!(
        (session_cost - by_message).abs() < 1e-9,
        "the stopped message keeps no turn: {session_cost} vs {by_message}"
    );
    let _ = std::fs::remove_file(pidfile);
    w.db.teardown().await
}

#[tokio::test]
async fn a_crash_mid_turn_keeps_the_partial_chat_and_continues() -> Result<()> {
    let w = agent_support::world().await?;
    let id = session::start(&w, &w.admin_cookie, "crash_mid_turn", "").await?;
    let v = session::wait(&w, &id, session::ended).await?;
    assert_eq!(v["ended_by"], json!("crash"), "{v:#}");
    let run = session::run(&w, &id).await?;
    assert_eq!(run["status"], json!("failed"));
    assert_eq!(run["exec"]["error_kind"], json!("agent_failed"));
    let k = kinds(&session::transcript(&w, &id).await?);
    assert!(k.contains(&"tool_use".to_owned()), "{k:?}");
    assert!(!k.contains(&"turn".to_owned()), "{k:?}");
    let (status, sent) = session::send(&w, &w.admin_cookie, &id, "again scenario:turn").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{sent:?}");
    session::wait(&w, &id, session::turns(1)).await?;
    let (session_cost, by_message) = costs(&w, &id).await?;
    assert!(
        (session_cost - by_message).abs() < 1e-9,
        "the crashed message keeps no turn: {session_cost} vs {by_message}"
    );
    w.db.teardown().await
}

#[tokio::test]
async fn a_server_restart_interrupts_and_the_session_continues() -> Result<()> {
    let w = agent_support::world().await?;
    let id = session::start(&w, &w.admin_cookie, "turn", "").await?;
    session::wait(&w, &id, session::turns(1)).await?;
    // The shutdown path: every runner is told to stop, every lease ends `interrupted`.
    w.state.hub.cancel_all();
    switchyard::server::runs_supervisor::interrupt_leftovers(&w.stores.run()).await;
    let v = session::wait(&w, &id, session::ended).await?;
    assert_eq!(v["ended_by"], json!("interrupted"), "{v:#}");
    assert_eq!(session::run(&w, &id).await?["status"], json!("interrupted"));
    assert!(v["resumable_until"].is_string());
    let (status, sent) =
        session::send(&w, &w.admin_cookie, &id, "still there? scenario:turn").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{sent:?}");
    let v = session::wait(&w, &id, session::turns(2)).await?;
    assert_eq!(v["runs"].as_array().map(Vec::len), Some(2));
    w.db.teardown().await
}

/// The session's cost and the sum of its messages' costs (each turn charged once).
async fn costs(w: &crate::nested_support::World, session: &str) -> Result<(f64, f64)> {
    use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
    let row =
        w.db.conn
            .query_one(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT s.cost_usd::float8 AS session, \
                   (SELECT COALESCE(SUM(m.cost_usd), 0)::float8 FROM agent_messages m \
                     WHERE m.session_id = s.id) AS messages \
                 FROM agent_sessions s WHERE s.id = $1",
                [session.parse::<uuid::Uuid>()?.into()],
            ))
            .await?
            .context("session")?;
    Ok((row.try_get("", "session")?, row.try_get("", "messages")?))
}

async fn token_hash(w: &crate::nested_support::World, run: &str) -> Result<Option<String>> {
    use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
    let row =
        w.db.conn
            .query_one(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT run_token_hash FROM runs WHERE id = $1",
                [run.parse::<uuid::Uuid>()?.into()],
            ))
            .await?
            .context("run")?;
    Ok(row.try_get("", "run_token_hash")?)
}
