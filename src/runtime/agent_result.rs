//! How an agent job's end becomes its run (roadmap Fáze 7, design §7.2 step 9) — pure.
//!
//! The value is the CLI's `structured_output`, masked once more (refused when a secret lies
//! outside its strings; the runner masked it from the CLI's raw text, whose digits a parse may
//! rewrite, and the frame carries the value in serde's own text, which this re-check reads whole)
//! and validated against the agent's `output_schema` — the
//! same value every caller gets (Rozhodnutí 7/Q7). Everything else (CLI version, model, session,
//! turns, cost, the final text, stderr) is in `runs.exec`. In order: `timeout` past `max_duration`; `runner_not_logged_in` (the operator's CLI has no login,
//! R7/Q2); `agent_failed` without a `result` event (a crash); `budget_exceeded` / `max_turns` from
//! the CLI's `subtype`; `agent_failed` for any other error; `mcp_unavailable` when a switchyard
//! server did not connect; `output_schema_violation` for a missing or non-conforming result.

use serde_json::{Value, json};

use crate::command::output;
use crate::exec::Finished;
use crate::runner::protocol::{
    AgentReport, SUBTYPE_MAX_BUDGET, SUBTYPE_MAX_TURNS, SUBTYPE_SUCCESS, SY_SERVER_PREFIX,
};
use crate::store::RunOutcome;

use super::body::Body;
use super::job_result::{process, violation};

pub(crate) const NOT_LOGGED_IN: &str = "runner_not_logged_in: the runner's Claude CLI is not \
     logged in — its operator logs it in (`claude login` for the daemon's user with \
     SY_RUNNER_CLAUDE_CONFIG_DIR, or ANTHROPIC_API_KEY / CLAUDE_CODE_OAUTH_TOKEN in the daemon's \
     environment); switchyard holds no Claude credential";

/// `exec.agent`'s `subtype` and `mcp_failed` as stored: they arrive as the runner masked them,
/// but for the constants compared here (`runner::protocol::COMPARED_SUBTYPES`,
/// `SY_SERVER_PREFIX`), so they are masked again — never trusting the runner.
fn shown_names(r: &AgentReport, secrets: &[Vec<u8>]) -> (Option<String>, Vec<String>) {
    let shown = |name: &str| output::mask_text(name, secrets);
    (
        r.subtype.as_deref().map(shown),
        r.mcp_failed.iter().map(|m| shown(m)).collect(),
    )
}

fn failed(mut exec: Value, outcome: RunOutcome, kind: &str, message: String) -> Body {
    exec["error_kind"] = json!(kind);
    Body {
        outcome,
        error: Some(message),
        exec: Some(exec),
        ..Body::default()
    }
}

/// The body of a finished agent job and the cost it reported.
pub(crate) fn finished(
    f: &Finished,
    schema: &Value,
    secrets: &[Vec<u8>],
    max: usize,
) -> (Body, Option<f64>) {
    let mut exec = json!({"backend": "runner"});
    process(&mut exec, f, secrets, max);
    // The stream-json log is in run_events (stream `agent`); the exec keeps no copy of it.
    exec["stdout"] = json!(null);
    let Some(r) = &f.agent else {
        let body = failed(
            exec,
            RunOutcome::Error,
            "agent_failed",
            "agent_failed: the runner reported nothing about the agent".into(),
        );
        return (body, None);
    };
    let cost = r.total_cost_usd;
    let (subtype, mcp_failed) = shown_names(r, secrets);
    exec["agent"] = json!({
        "cli_version": r.cli_version,
        "model": r.model,
        "session_id": r.session_id,
        "num_turns": r.num_turns,
        "subtype": subtype,
        "is_error": r.is_error,
        "mcp_failed": mcp_failed,
        "text": r.text.as_deref().map(|t| output::mask_text(t, secrets)),
    });
    exec["cost_usd"] = json!(cost);
    let body = if f.timed_out {
        failed(
            exec,
            RunOutcome::Timeout,
            "timeout",
            "timeout: the agent passed its max_duration and was killed".into(),
        )
    } else if r.not_logged_in {
        failed(
            exec,
            RunOutcome::Error,
            "runner_not_logged_in",
            NOT_LOGGED_IN.into(),
        )
    } else if r.subtype.is_none() {
        let why = match f.exit_code {
            Some(c) => format!("the CLI exited with code {c} without a result"),
            None => "the CLI ended without a result".into(),
        };
        failed(
            exec,
            RunOutcome::Error,
            "agent_failed",
            format!("agent_failed: {why}"),
        )
    } else if r.subtype.as_deref() == Some(SUBTYPE_MAX_BUDGET) {
        failed(
            exec,
            RunOutcome::BudgetExceeded,
            "budget_exceeded",
            "budget_exceeded: the agent reached its max_budget_usd".into(),
        )
    } else if r.subtype.as_deref() == Some(SUBTYPE_MAX_TURNS) {
        failed(
            exec,
            RunOutcome::Error,
            "max_turns",
            "max_turns: the agent ran out of turns".into(),
        )
    } else if r.is_error || r.subtype.as_deref() != Some(SUBTYPE_SUCCESS) || f.exit_code != Some(0)
    {
        failed(
            exec,
            RunOutcome::Error,
            "agent_failed",
            format!("agent_failed: the CLI reported {subtype:?}"),
        )
    } else if r.mcp_failed.iter().any(|m| m.starts_with(SY_SERVER_PREFIX)) {
        failed(
            exec,
            RunOutcome::Error,
            "mcp_unavailable",
            format!("mcp_unavailable: switchyard endpoint(s) {mcp_failed:?} did not connect"),
        )
    } else {
        match &r.structured_output {
            None => violation(
                exec,
                "the agent returned no structured output (a runner leaves out one holding a \
                 secret outside its strings)"
                    .into(),
                None,
            ),
            Some(v) => match output::masked_value(v, secrets) {
                None => violation(
                    exec,
                    "the agent's structured output holds a secret outside its strings".into(),
                    None,
                ),
                Some(v) => match crate::schema::output::validate(schema, &v) {
                    Ok(()) => Body {
                        outcome: RunOutcome::Ok,
                        value: Some(v),
                        exec: Some(exec),
                        ..Body::default()
                    },
                    Err(errors) => violation(
                        exec,
                        format!(
                            "the result does not match output_schema: {}",
                            errors.join("; ")
                        ),
                        Some(v.to_string()),
                    ),
                },
            },
        }
    };
    (body, cost)
}

/// The body of a finished session job and why it ended (Fáze 8): `timeout` past
/// `max_duration`; `runner_not_logged_in`; `budget` (`budget_exceeded`) when its last turn hit
/// `max_budget_usd`; `crash` (`agent_failed`) for a non-zero exit, a turn cut short; else it
/// ended well — `idle` when the runner closed its stdin after the idle timeout, `exited` when the
/// CLI ended by itself. The value is the session's, set by the caller.
pub(crate) fn session_finished(
    f: &Finished,
    secrets: &[Vec<u8>],
    max: usize,
) -> (Body, &'static str) {
    let mut exec = json!({"backend": "runner"});
    process(&mut exec, f, secrets, max);
    exec["stdout"] = json!(null);
    let Some(r) = &f.agent else {
        let body = failed(
            exec,
            RunOutcome::Error,
            "agent_failed",
            "agent_failed: the runner reported nothing about the agent".into(),
        );
        return (body, "crash");
    };
    let (subtype, mcp_failed) = shown_names(r, secrets);
    exec["agent"] = json!({
        "cli_version": r.cli_version,
        "model": r.model,
        "session_id": r.session_id,
        "num_turns": r.num_turns,
        "subtype": subtype,
        "is_error": r.is_error,
        "mcp_failed": mcp_failed,
        "idle_closed": r.idle_closed,
    });
    if f.timed_out {
        let message = "timeout: the session passed its max_duration and was killed".into();
        (
            failed(exec, RunOutcome::Timeout, "timeout", message),
            "timeout",
        )
    } else if r.not_logged_in {
        let body = failed(
            exec,
            RunOutcome::Error,
            "runner_not_logged_in",
            NOT_LOGGED_IN.into(),
        );
        (body, "runner_not_logged_in")
    } else if r.subtype.as_deref() == Some(SUBTYPE_MAX_BUDGET) {
        let message = "budget_exceeded: the session reached its max_budget_usd".into();
        let body = failed(exec, RunOutcome::BudgetExceeded, "budget_exceeded", message);
        (body, "budget")
    } else if f.exit_code != Some(0) {
        let why = match f.exit_code {
            Some(c) => format!("the CLI exited with code {c} mid-session"),
            None => "the CLI was killed mid-session".into(),
        };
        let body = failed(
            exec,
            RunOutcome::Error,
            "agent_failed",
            format!("agent_failed: {why}"),
        );
        (body, "crash")
    } else {
        let ended_by = if r.idle_closed { "idle" } else { "exited" };
        let body = Body {
            outcome: RunOutcome::Ok,
            exec: Some(exec),
            ..Body::default()
        };
        (body, ended_by)
    }
}

#[cfg(test)]
#[path = "agent_result_tests.rs"]
mod tests;
