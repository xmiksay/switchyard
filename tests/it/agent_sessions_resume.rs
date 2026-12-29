//! Continuing a session (roadmap Fáze 8, Rozhodnutí 8/Q3): only over the approved definition it
//! started with (`409 session_definition_changed`, the message not kept), only while the runner
//! still holds its workspace (gone: the run fails `session_gone` and the session no longer
//! continues), only on that runner — another eligible runner never takes it — and never through
//! a symlink out of the workspace the agent planted in an earlier run (#60: `setup_failed`).

use crate::agent_support::{self, session};
use crate::command_support::runner;
use crate::common::versions;

use anyhow::{Context, Result};
use axum::http::StatusCode;
use serde_json::json;

use switchyard::model::Scope;

#[tokio::test]
async fn a_changed_definition_refuses_the_continuation() -> Result<()> {
    let w = agent_support::world().await?;
    let id = session::start(&w, &w.admin_cookie, "turn", "").await?;
    session::wait(&w, &id, session::turns(1)).await?;
    session::stop(&w, &w.admin_cookie, &id).await;
    let ended = session::wait(&w, &id, session::ended).await?;
    let until = ended["resumable_until"].clone();
    assert!(until.is_string(), "{ended:#}");
    let mut changed = session::chatty();
    changed.description = Some("Chats differently".into());
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::agent("chatty", &changed)],
    )
    .await?;
    let (status, body) = session::send(&w, &w.admin_cookie, &id, "hi").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body:?}");
    assert_eq!(body["error"], json!("session_definition_changed"));
    let (_, v) = session::get(&w, &w.admin_cookie, &id).await;
    assert_eq!(v["phase"], json!("ended"), "{v:#}");
    assert_eq!(v["messages"].as_array().map(Vec::len), Some(1), "not kept");
    // The workspace's expiry did not move, so neither does the window a refusal puts back.
    assert_eq!(v["resumable_until"], until, "{v:#}");
    w.db.teardown().await
}

#[tokio::test]
async fn a_lost_workspace_ends_the_session_for_good() -> Result<()> {
    let w = agent_support::world().await?;
    let id = session::start(&w, &w.admin_cookie, "turn", "").await?;
    session::wait(&w, &id, session::turns(1)).await?;
    session::stop(&w, &w.admin_cookie, &id).await;
    session::wait(&w, &id, session::ended).await?;
    let ws = session::workspace(&id).context("the session's workspace")?;
    std::fs::remove_dir_all(ws)?;
    let (status, sent) = session::send(&w, &w.admin_cookie, &id, "hello?").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{sent:?}");
    let next = sent["run_id"].as_str().context("run_id")?.to_owned();
    let v = session::wait(&w, &id, |v| {
        session::ended(v) && v["current_run_id"] == json!(next)
    })
    .await?;
    assert_eq!(v["ended_by"], json!("session_gone"), "{v:#}");
    assert!(v["resumable_until"].is_null());
    let run = session::run(&w, &next).await?;
    assert_eq!(run["exec"]["error_kind"], json!("session_gone"), "{run:#}");
    let (status, body) = session::send(&w, &w.admin_cookie, &id, "anyone?").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body:?}");
    assert_eq!(body["error"], json!("session_not_resumable"));
    w.db.teardown().await
}

#[tokio::test]
async fn a_symlink_out_planted_by_the_agent_fails_the_continuation() -> Result<()> {
    let w = agent_support::world().await?;
    let outside = agent_support::outside::Outside::new()?;
    // The first run's agent replaces `.claude` by a link out of its workspace.
    let plant = format!("plantclaude:{}", outside.0.display());
    let id = session::start(&w, &w.admin_cookie, "turn", &plant).await?;
    session::wait(&w, &id, session::turns(1)).await?;
    session::stop(&w, &w.admin_cookie, &id).await;
    session::wait(&w, &id, session::ended).await?;
    let (status, sent) = session::send(&w, &w.admin_cookie, &id, "more scenario:turn").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{sent:?}");
    let next = sent["run_id"].as_str().context("run_id")?.to_owned();
    let v = session::wait(&w, &id, |v| {
        session::ended(v) && v["current_run_id"] == json!(next)
    })
    .await?;
    assert_eq!(v["ended_by"], json!("setup_failed"), "{v:#}");
    assert!(v["resumable_until"].is_null());
    let run = session::run(&w, &next).await?;
    assert_eq!(run["exec"]["error_kind"], json!("setup_failed"), "{run:#}");
    assert!(
        run["errors"][0]["message"]
            .as_str()
            .is_some_and(|e| e.contains(".claude is a symlink pointing outside the workspace")),
        "{run:#}"
    );
    outside.untouched();
    w.db.teardown().await
}

#[tokio::test]
async fn a_continuation_stays_on_its_runner() -> Result<()> {
    let (w, addr) = crate::command_support::world_runner(Some(2), &[]).await?;
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::agent("chatty", &session::chatty())],
    )
    .await?;
    let id = session::start(&w, &w.admin_cookie, "turn", "").await?;
    // Ended by its idle timeout, so the run records its runner.
    session::wait(&w, &id, session::ended).await?;
    let first = session::run(&w, &id).await?;
    let holder = first["exec"]["runner"]["id"].clone();
    assert!(holder.is_string(), "{first:#}");
    // A second eligible runner that would win every tie by its name.
    let other = runner::runner(&w, addr, "a-runner", Scope::Space, &["test"], 2).await?;
    let (status, sent) = session::send(&w, &w.admin_cookie, &id, "more scenario:turn").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{sent:?}");
    let next = sent["run_id"].as_str().context("run_id")?.to_owned();
    session::wait(&w, &id, |v| {
        session::ended(v) && v["current_run_id"] == json!(next)
    })
    .await?;
    let run = session::run(&w, &next).await?;
    assert_eq!(run["exec"]["runner"]["id"], holder, "{run:#}");
    assert_ne!(holder, json!(other.id));
    w.db.teardown().await
}
