//! A continued session loads its agent's scope variables again (roadmap Fáze 12, Rozhodnutí 12):
//! the resumed process gets them in its environment and masked in its output, and a variable
//! deleted since the session ended refuses the continuation (`missing_var`).

use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use axum::http::StatusCode;
use serde_json::json;

use switchyard::model::Scope;
use switchyard::secret::Secret;

use crate::agent_support::{self, session};
use crate::common::versions;
use crate::nested_support::World;

const CHAT_SECRET: &str = "resumed-chat-secret-never-shown";

/// `chatty` naming `CHAT_SECRET`, the variable set, and one session that has ended; its id.
async fn ended_session_with_a_variable(w: &World) -> Result<String> {
    w.stores
        .var()
        .set(
            Scope::Space,
            "CHAT_SECRET",
            &Secret::for_tests(CHAT_SECRET),
            Some(w.admin_id),
        )
        .await?;
    let mut chatty = session::chatty();
    chatty.vars = ["CHAT_SECRET".to_owned()].into();
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::agent("chatty", &chatty)],
    )
    .await?;
    let id = session::start(w, &w.admin_cookie, "turn", "").await?;
    session::wait(w, &id, session::turns(1)).await?;
    session::stop(w, &w.admin_cookie, &id).await;
    session::wait(w, &id, session::ended).await?;
    Ok(id)
}

/// Continues the ended session; the new run's id once that run has ended too.
async fn continue_session(w: &World, id: &str) -> Result<String> {
    let (status, sent) = session::send(w, &w.admin_cookie, id, "more scenario:turn").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{sent:?}");
    let next = sent["run_id"].as_str().context("run_id")?.to_owned();
    session::wait(w, id, |v| {
        session::ended(v) && v["current_run_id"] == json!(next)
    })
    .await?;
    Ok(next)
}

#[tokio::test]
async fn a_continued_session_gets_its_variables_again() -> Result<()> {
    let w = agent_support::world().await?;
    let id = ended_session_with_a_variable(&w).await?;
    let dump = session::workspace(&id)
        .context("the session's workspace")?
        .join("ws/env-dump.txt");
    // The first run's dump goes, so the one read below is the continued run's.
    std::fs::remove_file(&dump)?;
    let next = continue_session(&w, &id).await?;
    assert_ne!(next, id);
    let until = Instant::now() + Duration::from_secs(20);
    let env = loop {
        match std::fs::read_to_string(&dump) {
            Ok(env) => break env,
            Err(_) if Instant::now() > until => bail!("no env dump from the continued run"),
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    };
    assert!(
        env.contains(&format!("CHAT_SECRET={CHAT_SECRET}")),
        "the continued process got its variable"
    );
    let output = agent_support::stream_lines(&w, &next, "chat")
        .await?
        .join("\n");
    assert!(!output.is_empty(), "the continued run chatted");
    assert!(!output.contains(CHAT_SECRET), "masked in the output");
    assert!(
        !crate::command_support::all_run_text(&w)
            .await?
            .contains(CHAT_SECRET)
    );
    w.db.teardown().await
}

#[tokio::test]
async fn a_deleted_variable_refuses_the_continuation() -> Result<()> {
    let w = agent_support::world().await?;
    let id = ended_session_with_a_variable(&w).await?;
    assert!(w.stores.var().delete(Scope::Space, "CHAT_SECRET").await?);
    let next = continue_session(&w, &id).await?;
    let run = session::run(&w, &next).await?;
    assert_eq!(run["exec"]["error_kind"], json!("missing_var"), "{run:#}");
    assert!(
        run["errors"][0]["message"]
            .as_str()
            .is_some_and(|e| e.contains("CHAT_SECRET")),
        "{run:#}"
    );
    assert!(run["exec"]["runner"].is_null(), "never dispatched: {run:#}");
    w.db.teardown().await
}
