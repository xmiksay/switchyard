//! `command(slug, args)` from a script (roadmap Fáze 4, T8): the manifest (I1 — only the commands
//! in the script's `commands`), one call of the calling run's budget, then a child run of the
//! command's package plan (`channel = script`, `target_kind = command`) — the same tree, Stop,
//! review lineage and event stream as `endpoint()`. A draft follows its command's draft rules
//! (Rozhodnutí 4/O2) inside that child.
//!
//! `Ok` for every process that ran to its end, whatever its exit code (the script decides);
//! `Err(#{kind, message, run_id?})` otherwise — `timeout` still carries the output so far.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::model::Slug;
use crate::resolve::EndpointPlan;
use crate::store::{RunChannel, RunOutcome, RunState};

use super::budget::BudgetMeter;
use super::child::ChildCall;
use super::error_object::refusal;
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
    let ran = result
        .exec
        .as_ref()
        .is_some_and(|e| e.get("exit_code").is_some());
    let kind = result
        .exec
        .as_ref()
        .and_then(|e| e.get("error_kind"))
        .and_then(Value::as_str)
        .unwrap_or("run_failed")
        .to_owned();
    if ran && result.outcome != Some(RunOutcome::Timeout) {
        let mut value = result.value.unwrap_or(Value::Null);
        value["run_id"] = json!(result.run_id);
        return Ok(value);
    }
    let mut error = json!({
        "kind": match result.status {
            RunState::Expired => "expired",
            RunState::Interrupted => "interrupted",
            RunState::Cancelled => "cancelled",
            RunState::TimedOut if !ran => "timeout",
            _ => kind.as_str(),
        },
        "message": result.error.unwrap_or_else(|| "the command run failed".to_owned()),
        "status": null,
        "run_id": result.run_id,
    });
    if let Some(Value::Object(output)) = result.value {
        for key in ["stdout", "stderr", "exit_code", "signal", "truncated"] {
            if let Some(v) = output.get(key) {
                error[key] = v.clone();
            }
        }
    }
    if let Some(param) = result.exec.as_ref().and_then(|e| e.get("param")).cloned() {
        error["param"] = param;
    }
    Err(error)
}
