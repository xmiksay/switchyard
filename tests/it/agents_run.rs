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
        "--allowedTools=Read --allowedTools=mcp__sy-cmds__* --disallowedTools=AskUserQuestion",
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

/// Puts `reviewer` with one setup step running `script`.
async fn with_setup(w: &nested_support::World, script: Vec<String>) -> Result<()> {
    let mut spec = agent_support::reviewer();
    spec.setup =
        serde_json::from_value(json!([{"run": {"script": script, "max_duration_ms": 5000}}]))?;
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::agent("reviewer", &spec)],
    )
    .await?;
    Ok(())
}

/// #60: symlinks a setup step (as a repo checked out at `.` could) plants inside the workspace —
/// `.claude -> config/claude`, its `skills -> ../../skills`, `.mcp.json -> real.json` — are used
/// as they are: the job's files land in their targets and the run succeeds.
#[tokio::test]
async fn planted_symlinks_inside_the_workspace_are_used() -> Result<()> {
    let w = agent_support::world().await?;
    with_setup(
        &w,
        vec![
            "mkdir -p config/claude skills".into(),
            "ln -s config/claude .claude".into(),
            "ln -s ../../skills config/claude/skills".into(),
            "ln -s real.json .mcp.json".into(),
        ],
    )
    .await?;
    let body = run(&w, "success").await;
    assert_eq!(body["status"], json!("succeeded"), "{body:?}");
    let err = stderr(&body);
    for needle in [
        ".claude/agents/reader.md",
        ".claude/skills/review-pr/SKILL.md",
        "/mcp/cmds",
    ] {
        assert!(err.contains(needle), "{needle:?} not in {err}");
    }
    w.db.teardown().await
}

/// #60: a planted symlink out of the workspace on a path the runner writes — `.claude` itself,
/// the agent's skill directory (a relative link climbing out of the run's directory), the
/// `.mcp.json` — fails the run `setup_failed` naming the link, before the CLI starts and with
/// nothing written outside.
#[tokio::test]
async fn planted_symlinks_out_of_the_workspace_fail_the_run() -> Result<()> {
    let w = agent_support::world().await?;
    let outside = agent_support::outside::Outside::new()?;
    let out = outside.0.display().to_string();
    // A runner's workspace is `{workdir}/{run}/ws` and its workdir sits directly in
    // `CARGO_TARGET_TMPDIR` (`command_support::runner`), as does `outside`: five levels up
    // from `ws/.claude/skills`.
    let climb = format!("../../../../../{}/skill", outside.name());
    let cases = [
        (".claude", vec![format!("ln -s '{out}' .claude")]),
        (
            ".claude/skills/review-pr",
            vec![
                "mkdir -p .claude/skills".into(),
                format!("ln -s '{climb}' .claude/skills/review-pr"),
            ],
        ),
        (".mcp.json", vec![format!("ln -s '{out}/target' .mcp.json")]),
    ];
    for (link, script) in cases {
        with_setup(&w, script).await?;
        let body = run(&w, "success").await;
        assert_eq!(body["status"], json!("failed"), "{link}: {body:?}");
        assert_eq!(body["exec"]["error_kind"], json!("setup_failed"), "{link}");
        // After the last setup step: preparing the workspace.
        assert_eq!(body["exec"]["setup"]["step"], json!(1), "{link}");
        let error = body["error"].as_str().unwrap_or_default();
        assert!(
            error.contains(&format!(
                "setup_failed: preparing the workspace: workspace path {link} is a symlink pointing outside"
            )),
            "{link}: {error}"
        );
        let lines =
            agent_support::agent_lines(&w, body["run_id"].as_str().unwrap_or_default()).await?;
        assert!(lines.is_empty(), "{link}: the CLI ran: {lines:?}");
        outside.untouched();
    }
    w.db.teardown().await
}

/// Short scope variables in what the CLI generates (#59): `ess` in `success`, `nec` in the MCP
/// server's `connected` status, `42` in numbers of the result. The CLI's subtype and status
/// still compare (the stored subtype is hidden), but a result with the secret in a number's
/// text (`1423`, `42`) is withheld by the runner: an `output_schema_violation`, no value.
#[tokio::test]
async fn short_secrets_in_cli_names_keep_their_meaning_and_in_numbers_withhold_the_value()
-> Result<()> {
    use switchyard::{model::Scope, secret::Secret};
    let w = agent_support::world().await?;
    for (name, value) in [("SUB", "ess"), ("STAT", "nec"), ("NUM", "42")] {
        w.stores
            .var()
            .set(
                Scope::Space,
                name,
                &Secret::for_tests(value),
                Some(w.admin_id),
            )
            .await?;
    }
    let mut reviewer = agent_support::reviewer();
    reviewer.vars = ["SUB", "STAT", "NUM"].map(str::to_owned).into();
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::agent("reviewer", &reviewer)],
    )
    .await?;
    let body = run(&w, "numbers").await;
    assert_eq!(body["status"], json!("failed"), "{body:?}");
    assert_eq!(body["value"], json!(null));
    assert_eq!(
        body["exec"]["error_kind"],
        json!("output_schema_violation"),
        "not agent_failed: the subtype compared as `success`"
    );
    assert!(!body.to_string().contains("1423"), "{body:?}");
    assert_eq!(
        body["exec"]["agent"]["subtype"],
        json!("*** (contains a secret)")
    );
    assert_eq!(body["exec"]["agent"]["mcp_failed"], json!([]));
    w.db.teardown().await
}
