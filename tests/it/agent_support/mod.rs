//! The Fáze 7 agent world: the command world (`command_support`: a served router and the real
//! runner daemon, whose `SY_RUNNER_CLAUDE` is the fake `tests/fixtures/fake_claude/claude`) plus
//! the space skill `review-pr` and the space agent `reviewer` (label `test`, endpoint `cmds`,
//! output `{verdict}`, the prompt template choosing the fake CLI's scenario from `vars.scenario`)
//! and the space session agent `chatty` (Fáze 8: idle timeout 2 s; [`session`]).

pub mod outside;
pub mod session;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use crate::command_support;
use crate::common::versions;
use crate::nested_support::World;

pub use switchyard::agent::{AgentSpec, SkillSpec};

pub fn skill() -> SkillSpec {
    serde_json::from_value(json!({
        "description": "Review a pull request.",
        "body": "Check the diff.",
        "files": {"checklist.md": "- [ ] tests"},
    }))
    .expect("skill")
}

/// The reviewer: `{{scenario}}` picks the fake CLI's script; the host's home is named so the fake
/// can report a `LEAK`.
pub fn reviewer() -> AgentSpec {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/root".into());
    serde_json::from_value(json!({
        "description": "Reviews",
        "model": "claude-fake",
        "max_budget_usd": 1.0,
        "prompt_template": format!("scenario:{{{{scenario}}}} real_home:{home} {{{{extra}}}}"),
        "params": [
            {"name": "scenario", "type": "string", "required": true},
            {"name": "extra", "type": "string"},
        ],
        "output_schema": {
            "type": "object",
            "required": ["verdict"],
            "properties": {"verdict": {"enum": ["approve", "comment", "request_changes"]}},
        },
        "endpoints": ["cmds"],
        "skills": ["review-pr"],
        "subagents": {"reader": {"description": "Reads tests", "prompt": "Read the tests."}},
        "allowed_tools": ["Read", "mcp__sy-cmds__*"],
        "runner": {"labels": ["test"]},
        "max_duration_ms": 4000,
        "queue_ttl_ms": 5000,
    }))
    .expect("agent")
}

/// The command world plus `review-pr` and `reviewer`, approved.
pub async fn world() -> Result<World> {
    let w = command_support::world().await?;
    versions::put(
        &w.stores,
        w.admin_id,
        vec![
            versions::skill("review-pr", &skill()),
            versions::agent("reviewer", &reviewer()),
            versions::agent("chatty", &session::chatty()),
        ],
    )
    .await?;
    Ok(w)
}

/// `POST /api/agents/{slug}/test` as `cookie`.
pub async fn test_run(w: &World, cookie: &str, slug: &str, args: Value) -> (StatusCode, Value) {
    w.json(
        Method::POST,
        &format!("/api/agents/{slug}/test"),
        None,
        Some(cookie),
        Some(args),
    )
    .await
}

/// The run's `agent` stream lines.
pub async fn agent_lines(w: &World, run_id: &str) -> Result<Vec<String>> {
    stream_lines(w, run_id, "agent").await
}

/// The run's lines of one stream (`agent`, `chat`, `input`), oldest first.
pub async fn stream_lines(w: &World, run_id: &str, stream: &str) -> Result<Vec<String>> {
    let events = w.stores.run().events(run_id.parse()?, 0, 10_000).await?;
    Ok(events
        .into_iter()
        .filter(|(_, s, _)| s == stream)
        .map(|(_, _, line)| line)
        .collect())
}
