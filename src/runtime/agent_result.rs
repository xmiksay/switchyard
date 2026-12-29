//! How an agent job's end becomes its run (roadmap Fáze 7, design §7.2 step 9) — pure.
//!
//! The value is the CLI's `structured_output`, masked once more and validated against the
//! agent's `output_schema` — the same value every caller gets (Rozhodnutí 7/Q7). Everything else
//! (CLI version, model, session, turns, cost, the final text, stderr) is in `runs.exec`. In
//! order: `timeout` past `max_duration`; `runner_not_logged_in` (the operator's CLI has no login,
//! R7/Q2); `agent_failed` without a `result` event (a crash); `budget_exceeded` / `max_turns` from
//! the CLI's `subtype`; `agent_failed` for any other error; `mcp_unavailable` when a switchyard
//! server did not connect; `output_schema_violation` for a missing or non-conforming result.

use serde_json::{Value, json};

use crate::command::output;
use crate::exec::Finished;
use crate::runner::protocol::AgentReport;
use crate::store::RunOutcome;

use super::body::Body;
use super::job_result::{process, violation};

pub(crate) const NOT_LOGGED_IN: &str = "runner_not_logged_in: the runner's Claude CLI is not \
     logged in — its operator logs it in (`claude login` for the daemon's user with \
     SY_RUNNER_CLAUDE_CONFIG_DIR, or ANTHROPIC_API_KEY / CLAUDE_CODE_OAUTH_TOKEN in the daemon's \
     environment); switchyard holds no Claude credential";

/// The report's CLI-generated names (`subtype`, `mcp_failed`) arrive raw, so that they compare
/// exactly; as stored or quoted, a long secret in one is masked and one holding a short secret
/// is hidden whole (`***` inside a known word would spell the secret out).
fn shown(scrub: &output::Scrub, name: &str) -> String {
    scrub
        .field(name)
        .unwrap_or_else(|| output::CONTAINS_SECRET.to_owned())
}

/// `exec.agent`'s `subtype` and `mcp_failed` as stored.
fn shown_names(r: &AgentReport, secrets: &[Vec<u8>]) -> (Option<String>, Vec<String>) {
    let scrub = output::Scrub::new(secrets);
    (
        r.subtype.as_deref().map(|t| shown(&scrub, t)),
        r.mcp_failed.iter().map(|m| shown(&scrub, m)).collect(),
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
    } else if r.subtype.as_deref() == Some("error_max_budget_usd") {
        failed(
            exec,
            RunOutcome::BudgetExceeded,
            "budget_exceeded",
            "budget_exceeded: the agent reached its max_budget_usd".into(),
        )
    } else if r.subtype.as_deref() == Some("error_max_turns") {
        failed(
            exec,
            RunOutcome::Error,
            "max_turns",
            "max_turns: the agent ran out of turns".into(),
        )
    } else if r.is_error || r.subtype.as_deref() != Some("success") || f.exit_code != Some(0) {
        failed(
            exec,
            RunOutcome::Error,
            "agent_failed",
            format!("agent_failed: the CLI reported {subtype:?}"),
        )
    } else if r.mcp_failed.iter().any(|m| m.starts_with("sy-")) {
        failed(
            exec,
            RunOutcome::Error,
            "mcp_unavailable",
            format!("mcp_unavailable: switchyard endpoint(s) {mcp_failed:?} did not connect"),
        )
    } else {
        match &r.structured_output {
            None => violation(exec, "the agent returned no structured output".into(), None),
            Some(v) => {
                let v = output::mask_json(v.clone(), secrets);
                match crate::schema::output::validate(schema, &v) {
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
                }
            }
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
    } else if r.subtype.as_deref() == Some("error_max_budget_usd") {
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
mod tests {
    use super::*;

    fn done(report: AgentReport) -> Finished {
        Finished {
            exit_code: Some(0),
            agent: Some(report),
            ..Finished::default()
        }
    }

    fn ok() -> AgentReport {
        AgentReport {
            subtype: Some("success".into()),
            structured_output: Some(json!({"verdict": "approve", "tok": "sk-1"})),
            total_cost_usd: Some(0.5),
            ..AgentReport::default()
        }
    }

    #[test]
    fn a_conforming_result_is_the_value_and_secrets_are_masked() {
        let schema = json!({"type": "object", "required": ["verdict"]});
        let (b, cost) = finished(&done(ok()), &schema, &[b"sk-1".to_vec()], 1000);
        assert_eq!(b.outcome, RunOutcome::Ok);
        assert_eq!(b.value, Some(json!({"verdict": "approve", "tok": "***"})));
        assert_eq!(cost, Some(0.5));
        assert_eq!(b.exec.unwrap()["cost_usd"], json!(0.5));
    }

    #[test]
    fn every_failure_has_its_kind() {
        let schema = json!({"type": "object", "required": ["missing"]});
        let kind = |f: Finished| {
            let (b, _) = finished(&f, &schema, &[], 1000);
            (
                b.outcome,
                b.exec.unwrap()["error_kind"]
                    .as_str()
                    .unwrap_or("")
                    .to_owned(),
            )
        };
        assert_eq!(kind(done(ok())).1, "output_schema_violation");
        let mut r = ok();
        r.subtype = Some("error_max_budget_usd".into());
        r.is_error = true;
        assert_eq!(
            kind(done(r)),
            (RunOutcome::BudgetExceeded, "budget_exceeded".into())
        );
        let mut f = done(AgentReport::default());
        f.exit_code = Some(1);
        assert_eq!(kind(f).1, "agent_failed");
        let mut f = done(ok());
        f.timed_out = true;
        assert_eq!(kind(f), (RunOutcome::Timeout, "timeout".into()));
        let r = AgentReport {
            not_logged_in: true,
            ..AgentReport::default()
        };
        assert_eq!(kind(done(r)).1, "runner_not_logged_in");
        let mut r = ok();
        r.mcp_failed = vec!["sy-cmds".into()];
        assert_eq!(kind(done(r)).1, "mcp_unavailable");
        assert_eq!(kind(Finished::default()).1, "agent_failed");
    }

    #[test]
    fn a_session_ends_by_idle_exit_crash_budget_or_timeout() {
        let end = |f: Finished| {
            let (b, by) = session_finished(&f, &[], 1000);
            (b.outcome, by)
        };
        let idle = AgentReport {
            idle_closed: true,
            ..AgentReport::default()
        };
        assert_eq!(end(done(idle.clone())), (RunOutcome::Ok, "idle"));
        assert_eq!(
            end(done(AgentReport::default())),
            (RunOutcome::Ok, "exited")
        );
        let mut crash = done(AgentReport::default());
        crash.exit_code = Some(1);
        assert_eq!(end(crash), (RunOutcome::Error, "crash"));
        let mut slow = done(idle);
        slow.timed_out = true;
        assert_eq!(end(slow), (RunOutcome::Timeout, "timeout"));
        let budget = AgentReport {
            subtype: Some("error_max_budget_usd".into()),
            ..AgentReport::default()
        };
        assert_eq!(end(done(budget)), (RunOutcome::BudgetExceeded, "budget"));
        assert_eq!(end(Finished::default()).1, "crash");
    }

    #[test]
    fn a_short_secret_never_turns_a_success_into_a_failure_and_names_are_stored_masked() {
        let schema = json!({});
        let secrets = [b"ess".to_vec(), b"y-".to_vec(), b"LONG-SECRET".to_vec()];
        let (b, _) = finished(&done(ok()), &schema, &secrets, 1000);
        assert_eq!(b.outcome, RunOutcome::Ok, "{:?}", b.error);
        let exec = b.exec.unwrap();
        assert_eq!(exec["agent"]["subtype"], json!(output::CONTAINS_SECRET));
        let mut r = ok();
        r.mcp_failed = vec!["sy-cmds".into()];
        let (b, _) = finished(&done(r), &schema, &secrets, 1000);
        let exec = b.exec.unwrap();
        assert_eq!(exec["error_kind"], json!("mcp_unavailable"));
        assert_eq!(
            exec["agent"]["mcp_failed"],
            json!([output::CONTAINS_SECRET])
        );
        assert!(!b.error.unwrap().contains("y-"));
        let mut r = ok();
        r.subtype = Some("error_LONG-SECRET".into());
        let (b, _) = finished(&done(r.clone()), &schema, &secrets, 1000);
        assert_eq!(
            b.error.as_deref(),
            Some(r#"agent_failed: the CLI reported Some("error_***")"#)
        );
        let (b, by) = session_finished(&done(r), &secrets, 1000);
        assert_eq!(by, "exited");
        assert_eq!(b.exec.unwrap()["agent"]["subtype"], json!("error_***"));
    }
}
