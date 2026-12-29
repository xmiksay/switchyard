//! Agents end to end against the fake `claude` (roadmap Fáze 7 "Hotovo"): success with the
//! structured result as the value and the cost recorded; schema violation; a failing setup that
//! never starts the CLI; a timeout; a crash; an exceeded budget; the operator's missing login —
//! and in every scenario the workspace never reads the host's `~/.claude`.

use crate::agent_support;
use crate::command_support;
use crate::common;
use crate::nested_support;

use anyhow::Result;
use serde_json::{Value, json};

use common::versions;

async fn run(w: &nested_support::World, scenario: &str) -> Value {
    let cookie = w.admin_cookie.clone();
    let (status, body) = agent_support::test_run(
        w,
        &cookie,
        "reviewer",
        json!({"vars": {"scenario": scenario}, "prompt": "PR #7"}),
    )
    .await;
    assert!(status.is_success(), "{status} {body:?}");
    body
}

fn stderr(body: &Value) -> String {
    body["exec"]["stderr"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

#[tokio::test]
async fn the_scenarios_end_as_designed() -> Result<()> {
    let w = agent_support::world().await?;
    let body = run(&w, "success").await;
    assert_eq!(body["status"], json!("succeeded"), "{body:?}");
    assert_eq!(body["value"], json!({"verdict": "approve", "findings": []}));
    assert_eq!(body["cost_usd"], json!(0.0123));
    assert_eq!(body["exec"]["agent"]["cli_version"], json!("2.1.0-fake"));
    assert_eq!(body["exec"]["agent"]["num_turns"], json!(3));
    let err = stderr(&body);
    for needle in [
        ".claude/agents/reader.md",
        ".claude/skills/review-pr/SKILL.md",
        ".claude/skills/review-pr/checklist.md",
        "/mcp/cmds",
        // The tool rules are flags only (#49), never a workspace settings.json.
        "--allowedTools Read,mcp__sy-cmds__*",
        "--disallowedTools AskUserQuestion",
        "--permission-mode default",
        "${SY_RUN_TOKEN}",
        "<input>",
    ] {
        assert!(err.contains(needle), "{needle:?} not in {err}");
    }
    assert!(!err.contains("settings.json"), "{err}");
    let lines = agent_support::agent_lines(&w, body["run_id"].as_str().unwrap_or_default()).await?;
    assert!(
        lines.iter().any(|l| l.contains("\"type\":\"result\"")),
        "{lines:?}"
    );
    // The same run as chat items (Fáze 8): every line whole JSON, the tool call and the turn.
    let chat = agent_support::stream_lines(&w, body["run_id"].as_str().unwrap_or_default(), "chat")
        .await?;
    let kinds: Vec<String> = chat
        .iter()
        .map(|l| serde_json::from_str::<Value>(l).map(|v| v["kind"].to_string()))
        .collect::<Result<_, _>>()?;
    for kind in [
        "\"system\"",
        "\"tool_use\"",
        "\"tool_result\"",
        "\"text\"",
        "\"turn\"",
    ] {
        assert!(kinds.iter().any(|k| k == kind), "{kind} not in {kinds:?}");
    }

    let body = run(&w, "schema_violation").await;
    assert_eq!(body["status"], json!("failed"), "{body:?}");
    assert_eq!(body["exec"]["error_kind"], json!("output_schema_violation"));

    let body = run(&w, "crash").await;
    assert_eq!(
        body["exec"]["error_kind"],
        json!("agent_failed"),
        "{body:?}"
    );

    let body = run(&w, "over_budget").await;
    assert_eq!(
        body["exec"]["error_kind"],
        json!("budget_exceeded"),
        "{body:?}"
    );
    assert_eq!(body["outcome"], json!("budget_exceeded"));
    assert_eq!(body["cost_usd"], json!(0.5));

    let body = run(&w, "not_logged_in").await;
    assert_eq!(
        body["exec"]["error_kind"],
        json!("runner_not_logged_in"),
        "{body:?}"
    );
    assert!(
        body["error"]
            .as_str()
            .unwrap_or_default()
            .contains("operator")
    );

    let started = std::time::Instant::now();
    let body = run(&w, "timeout").await;
    assert_eq!(body["status"], json!("timed_out"), "{body:?}");
    assert!(started.elapsed() < std::time::Duration::from_secs(20));

    let all = command_support::all_run_text(&w).await?;
    assert!(
        !all.contains("LEAK"),
        "the workspace reached the host's ~/.claude"
    );
    assert!(
        !all.contains("sy_run_"),
        "a run token reached a run's columns"
    );
    w.db.teardown().await
}

#[tokio::test]
async fn a_failing_setup_never_starts_the_agent() -> Result<()> {
    let w = agent_support::world().await?;
    let mut spec = agent_support::reviewer();
    spec.setup =
        serde_json::from_value(json!([{"run": {"script": ["exit 3"], "max_duration_ms": 5000}}]))?;
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::agent("reviewer", &spec)],
    )
    .await?;
    let body = run(&w, "success").await;
    assert_eq!(body["status"], json!("failed"), "{body:?}");
    assert_eq!(body["exec"]["error_kind"], json!("setup_failed"));
    assert_eq!(body["exec"]["setup"]["step"], json!(0));
    assert_eq!(body["cost_usd"], json!(null));
    let lines = agent_support::agent_lines(&w, body["run_id"].as_str().unwrap_or_default()).await?;
    assert!(lines.is_empty(), "the CLI ran: {lines:?}");
    w.db.teardown().await
}
