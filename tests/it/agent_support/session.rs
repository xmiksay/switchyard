//! The session agent `chatty` (roadmap Fáze 8) and the steps of a conversation with it over the
//! cookie API: its first message is `scenario:{{scenario}} {{extra}}` (the fake CLI's script, see
//! `tests/fixtures/fake_claude/claude`), its idle timeout 2 s, its workspace kept 10 min.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use super::AgentSpec;
use crate::nested_support::World;

pub fn chatty() -> AgentSpec {
    serde_json::from_value(json!({
        "description": "Chats",
        "mode": "session",
        "model": "claude-fake",
        "max_budget_usd": 1.0,
        "prompt_template": "scenario:{{scenario}} {{extra}}",
        "params": [
            {"name": "scenario", "type": "string", "required": true},
            {"name": "extra", "type": "string"},
        ],
        "endpoints": ["cmds"],
        "runner": {"labels": ["test"]},
        "max_duration_ms": 30000,
        "queue_ttl_ms": 5000,
        "idle_timeout_ms": 2000,
        "workspace_ttl_ms": 600000,
    }))
    .expect("chatty")
}

/// Starts a `chatty` session as `cookie`; its id.
pub async fn start(w: &World, cookie: &str, scenario: &str, extra: &str) -> Result<String> {
    let (status, body) = w
        .json(
            Method::POST,
            "/api/agents/chatty/sessions",
            None,
            Some(cookie),
            Some(json!({"vars": {"scenario": scenario, "extra": extra}})),
        )
        .await;
    if status != StatusCode::ACCEPTED {
        bail!("start: {status} {body:?}");
    }
    Ok(body["session_id"]
        .as_str()
        .context("session_id")?
        .to_owned())
}

pub async fn get(w: &World, cookie: &str, id: &str) -> (StatusCode, Value) {
    let path = format!("/api/agents/chatty/sessions/{id}");
    w.json(Method::GET, &path, None, Some(cookie), None).await
}

pub async fn send(w: &World, cookie: &str, id: &str, text: &str) -> (StatusCode, Value) {
    let path = format!("/api/agents/chatty/sessions/{id}/messages");
    w.json(
        Method::POST,
        &path,
        None,
        Some(cookie),
        Some(json!({"text": text})),
    )
    .await
}

pub async fn stop(w: &World, cookie: &str, id: &str) -> (StatusCode, Value) {
    let path = format!("/api/agents/chatty/sessions/{id}/stop");
    w.json(Method::POST, &path, None, Some(cookie), None).await
}

/// Polls the session (as the admin) until `done` holds; its last view. The deadline only bounds
/// a hung test: a loaded CI runner has taken over 20 s for a fake turn.
pub async fn wait(w: &World, id: &str, done: impl Fn(&Value) -> bool) -> Result<Value> {
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        let (status, v) = get(w, &w.admin_cookie, id).await;
        if status == StatusCode::OK && done(&v) {
            return Ok(v);
        }
        if Instant::now() > until {
            bail!("the session never got there: {status} {v:#}");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

pub fn turns(n: i64) -> impl Fn(&Value) -> bool {
    move |v| v["turns"].as_i64() >= Some(n) && v["status"] == json!("waiting_input")
}

pub fn ended(v: &Value) -> bool {
    v["phase"] == json!("ended")
}

/// The run's row (as the admin).
pub async fn run(w: &World, run_id: &str) -> Result<Value> {
    let (status, v) = w
        .json(
            Method::GET,
            &format!("/api/runs/{run_id}"),
            None,
            Some(&w.admin_cookie),
            None,
        )
        .await;
    if status != StatusCode::OK {
        bail!("run {run_id}: {status} {v:?}");
    }
    Ok(v)
}

/// A run's transcript: its `chat` and `input` items, in stored order.
pub async fn transcript(w: &World, run_id: &str) -> Result<Vec<Value>> {
    let events = w.stores.run().events(run_id.parse()?, 0, 10_000).await?;
    events
        .into_iter()
        .filter(|(_, s, _)| s == "chat" || s == "input")
        .map(|(_, _, line)| Ok(serde_json::from_str(&line)?))
        .collect()
}

/// The session workspaces' directory of every test runner's working directory.
pub fn workspace(session_id: &str) -> Option<std::path::PathBuf> {
    let base = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    std::fs::read_dir(base).ok()?.flatten().find_map(|e| {
        let p = e.path().join("sessions").join(session_id);
        p.is_dir().then_some(p)
    })
}

/// The fake CLI's `linger:` (see its header): after EOF the process waits for [`Self::release`],
/// so a test can send a message while the runner's idle timeout has closed stdin but the run
/// has not ended — the race Rozhodnutí 8's auto-continue answers.
pub struct Linger {
    path: std::path::PathBuf,
}

impl Linger {
    pub fn new() -> Self {
        let name = format!("linger-{}", uuid::Uuid::new_v4());
        Self {
            path: std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name),
        }
    }

    /// The token for a message's text.
    pub fn arg(&self) -> String {
        format!("linger:{}", self.path.display())
    }

    /// Waits until the process read EOF: the runner closed its stdin.
    pub async fn closed(&self) -> Result<()> {
        let eof = self.path.with_extension("eof");
        let until = Instant::now() + Duration::from_secs(60);
        while !eof.exists() {
            if Instant::now() > until {
                bail!("the session's stdin never closed");
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok(())
    }

    /// Lets the process exit.
    pub fn release(&self) -> Result<()> {
        std::fs::write(&self.path, b"").context("releasing the fake CLI")
    }
}

impl Drop for Linger {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_file(self.path.with_extension("eof"));
    }
}

/// Waits until message `message_id` of the session was handed to its run.
pub async fn delivered(w: &World, id: &str, message_id: &Value) -> Result<Value> {
    wait(w, id, |v| {
        v["messages"].as_array().is_some_and(|ms| {
            ms.iter()
                .any(|m| &m["message_id"] == message_id && !m["delivered_at"].is_null())
        })
    })
    .await
}

/// Waits until run `run_id` left the registry: its end — and whatever settling its session
/// started — is done.
pub async fn run_gone(w: &World, run_id: &str) -> Result<()> {
    let id: uuid::Uuid = run_id.parse()?;
    let until = Instant::now() + Duration::from_secs(60);
    while w.state.runs.running().contains(&id) {
        if Instant::now() > until {
            bail!("run {run_id} never ended");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Ok(())
}
