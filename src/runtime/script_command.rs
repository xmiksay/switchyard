//! `command(slug, args)` from a script (roadmap Fáze 4, R4/T8): the manifest (I1 — only the commands
//! in the script's `commands`), a script declared `read` runs only a `read` command (issue #52), one call of the calling run's budget, then a child run of the
//! command's package plan (`channel = script`, `target_kind = command`) — the same tree, Stop,
//! review lineage and event stream as `endpoint()`. A draft follows its command's draft rules
//! (Rozhodnutí 4/O2) inside that child.
//!
//! `Ok(result)` — the command's `$SY_RESULT` value, checked against its `output_schema`, the
//! same value every other caller gets (Rozhodnutí 7/Q7) — for a successful run;
//! `Err(#{kind, message, run_id, exit_code?, stdout?, stderr?})` otherwise (`exit` for a non-zero
//! exit code, `output_schema_violation`, `setup_failed`, `timeout`, …).

use std::sync::Arc;

use serde_json::{Value, json};

use crate::model::{Access, Slug};
use crate::resolve::EndpointPlan;
use crate::resolve::plan::ToolTarget;
use crate::store::{RunChannel, RunOutcome, RunState};

use super::budget::BudgetMeter;
use super::child::ChildCall;
use super::error_object::{read_only_refusal, refusal};
use super::run::RunLink;

pub(crate) async fn script_command(
    link: &RunLink<'_>,
    plan: &EndpointPlan,
    meter: &BudgetMeter,
    script: &Slug,
    command: &str,
    args: Value,
) -> Result<Value, Value> {
    let Some((exec, spec, started)) = link.run else {
        return Err(refusal(
            "unsupported",
            "command() is only available inside a run",
        ));
    };
    let not_declared = || {
        refusal(
            "not_declared",
            &format!("command {command:?} is not in this script's `commands` manifest"),
        )
    };
    let slug: Slug = command.parse().map_err(|_| not_declared())?;
    if !plan
        .script_commands
        .get(script)
        .is_some_and(|m| m.contains(&slug))
    {
        return Err(not_declared());
    }
    let package = plan.command_plans.get(&slug).ok_or_else(not_declared)?;
    if plan.script_reads_only(script)
        && package.target_access(&ToolTarget::Command(slug.clone())) == Access::Write
    {
        return Err(read_only_refusal(&format!("command {command:?}")));
    }
    if meter.reserve_calls(1).is_err() {
        return Err(refusal(
            "budget_exceeded",
            "command(): the run's call budget is exhausted",
        ));
    }
    let child = ChildCall {
        plan: Arc::clone(package),
        tool: slug.as_str().to_owned(),
        args,
        channel: RunChannel::Script,
        budgets: meter.remaining(),
        trigger: None,
    };
    let result = match exec.run_child(spec, started, link, child).await {
        Ok(r) => r,
        Err(e) => return Err(refusal("internal", &e.to_string())),
    };
    if result.outcome == Some(RunOutcome::Ok) {
        return Ok(result.value.unwrap_or(Value::Null));
    }
    let exec = result.exec.clone().unwrap_or(Value::Null);
    let kind = exec
        .get("error_kind")
        .and_then(Value::as_str)
        .unwrap_or("run_failed")
        .to_owned();
    let mut error = json!({
        "kind": match result.status {
            RunState::Expired => "expired",
            RunState::Interrupted => "interrupted",
            RunState::Cancelled => "cancelled",
            RunState::TimedOut if exec.get("exit_code").is_none() => "timeout",
            _ => kind.as_str(),
        },
        "message": result.error.unwrap_or_else(|| "the command run failed".to_owned()),
        "status": null,
        "run_id": result.run_id,
    });
    for key in ["exit_code", "signal", "stdout", "stderr", "param"] {
        if let Some(v) = exec.get(key) {
            error[key] = v.clone();
        }
    }
    Err(error)
}
