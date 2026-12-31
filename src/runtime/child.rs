//! Child runs (roadmap 2d, R2d/O3): a nested endpoint's tool called through its parent, and a
//! script's `endpoint()` call. The parent's run records what it handed over and got back; the
//! child's records the calls — under the parent's watchdog, in the same task, and in the same
//! event stream. Rights (R2d/O1/O2): nesting inside an approved space endpoint, and a manifest of an
//! approved space script, are definer rights; a personal endpoint or script reaching a space one
//! is checked on its owner's `call` every time; a draft follows §4/B1.

use std::sync::Arc;

use serde_json::Value;
use tokio::sync::watch;

use crate::model::{Budgets, Scope, Slug};
use crate::resolve::EndpointPlan;
use crate::resolve::draft::DraftEndpoint;
use crate::resolve::plan::PlannedTool;
use crate::store::{RunChannel, RunOutcome, RunState};

use super::registry::RunEvent;
use super::run::{Body, RunLink, Started};
use super::{Executor, ExecutorError, ParentRun, RunResult, RunSpec};

impl Executor {
    /// Starts `tool` of `plan` as a child of the run `parent_spec`/`started` and drives it to its
    /// end inline. Its cancel is its parent's: dropping the parent's body drops it, and the
    /// parent then ends whatever child it left behind.
    pub(crate) async fn run_child(
        &self,
        parent_spec: &RunSpec,
        started: &Started,
        link: &RunLink<'_>,
        child: ChildCall,
    ) -> Result<RunResult, ExecutorError> {
        let mut lineage = parent_spec
            .parent
            .as_ref()
            .map(|p| p.lineage.clone())
            .unwrap_or_default();
        if parent_spec.plan.scope == Scope::Space
            && let Some(endpoint) = parent_spec.plan.endpoint_slug()
        {
            lineage.push(endpoint.clone());
        }
        let mut ancestors = parent_spec
            .parent
            .as_ref()
            .map(|p| p.ancestors.clone())
            .unwrap_or_default();
        ancestors.push(started.id);
        let spec = RunSpec {
            plan: child.plan,
            tool: child.tool,
            args: child.args,
            who: parent_spec.who.clone(),
            caller: parent_spec.caller.clone(),
            delegation: parent_spec.delegation.clone(),
            channel: child.channel,
            parent: Some(ParentRun {
                id: started.id,
                deadline: started.deadline(),
                lineage,
                budgets: child.budgets,
                ancestors,
            }),
            trigger: child.trigger,
        };
        let child_started = self.start(&spec).await?;
        if let Some(events) = &link.events {
            events.publish(RunEvent::Child {
                run_id: child_started.id,
                parent_run_id: started.id,
            });
        }
        let (_keep, never) = watch::channel(false);
        Ok(Box::pin(self.drive(spec, child_started, never, link.events.clone())).await)
    }

    /// A nested endpoint's tool, called through its parent's plan.
    pub(super) async fn nested_tool(
        &self,
        spec: &RunSpec,
        started: &Started,
        link: &RunLink<'_>,
        tool: &PlannedTool,
        endpoint: &Slug,
        inner: &str,
    ) -> Body {
        let plan = &*spec.plan;
        let refused = |kind: &str, outcome, message| Body {
            kind: Some(kind.into()),
            ..Body::error(outcome, message)
        };
        let Some(nested) = plan.nested.get(endpoint) else {
            let message = format!(
                "nested endpoint {:?} is not on this plan",
                endpoint.as_str()
            );
            return refused("nested_endpoint_missing", RunOutcome::Error, message);
        };
        // Defence in depth: every entry point already filtered on the same gate.
        if !tool
            .gate
            .iter()
            .all(|e| crate::authz::owner_may_call(&spec.who, e))
        {
            let message = format!("unknown tool {:?}", tool.name);
            return refused("unknown_tool", RunOutcome::Denied, message);
        }
        if let Some(refusal) = draft_refusal(plan, endpoint) {
            return refused("draft_call_denied", RunOutcome::Denied, refusal);
        }
        let child = ChildCall {
            plan: Arc::clone(nested),
            tool: inner.to_owned(),
            args: spec.args.clone(),
            channel: RunChannel::Nested,
            budgets: tool.budgets,
            trigger: spec.trigger.clone(),
        };
        match self.run_child(spec, started, link, child).await {
            Ok(r) => Body {
                outcome: r.outcome.unwrap_or(RunOutcome::Error),
                kind: (!r.succeeded()).then(|| child_kind(&r).into()),
                value: r.value,
                error: r.error,
                failure: r.failure,
                ..Body::default()
            },
            Err(e) => refused("nested_start_failed", RunOutcome::Error, e.to_string()),
        }
    }
}

/// The kind of a nested tool's failure, for its parent's run-level entry (#88): the child's own
/// run-level entry's kind (its job's verdict, its own `kind` — `output_schema_violation`, a
/// grandchild's —, its script's failure, or how it was stopped), else how it ended when it was
/// stopped with no body, then its first failed call.
fn child_kind(r: &RunResult) -> String {
    let stopped = match r.status {
        RunState::TimedOut => Some("timeout"),
        RunState::Cancelled => Some("cancelled"),
        RunState::Interrupted => Some("interrupted"),
        RunState::Expired => Some("expired"),
        _ => None,
    };
    r.error_kind
        .clone()
        .or_else(|| stopped.map(str::to_owned))
        .or_else(|| {
            let error = r
                .calls
                .iter()
                .find_map(|c| super::error_object::of_outcome(&c.outcome));
            let kind = error.as_ref().and_then(|e| e.get("kind"));
            kind.and_then(Value::as_str).map(str::to_owned)
        })
        .unwrap_or_else(|| "nested_failed".to_owned())
}

/// What a child run is started with.
pub(crate) struct ChildCall {
    pub plan: Arc<EndpointPlan>,
    pub tool: String,
    pub args: Value,
    pub channel: RunChannel,
    pub budgets: Budgets,
    pub trigger: Option<super::TriggerEvent>,
}

/// §4/B1 for a draft reaching an approved endpoint its author may not call.
pub(crate) fn draft_refusal(plan: &EndpointPlan, endpoint: &Slug) -> Option<String> {
    let draft = plan.draft.as_ref()?;
    match draft.endpoints.get(endpoint) {
        Some(DraftEndpoint::Approved { callable: false }) => Some(format!(
            "draft_call_denied: the draft's author may not call endpoint {:?}",
            endpoint.as_str()
        )),
        _ => None,
    }
}

/// One `endpoint(name, tool, args)` from script `script` running on `plan` (roadmap 2d): the
/// manifest (I1), the rights (R2d/O1: an approved space script's manifest is definer rights; a
/// personal script reaching a space endpoint needs its owner's `call`; a draft follows §4/B1), the
/// tool as the endpoint exposes it (its ceiling and aliases — an aliased tool is not reachable
/// under its original name; only a `read` one from a script declared `read`, issue #52), then a
/// child run. The budget is shared (roadmap "Rozhodnutí 2d"):
/// `endpoint()` itself takes one call of the calling run, the child runs within the tighter of
/// what is left of it and the tool's own budgets, and its calls, bytes and pages are charged back
/// when it ends — the whole tree stays inside the caller's limits. `Err` is the error object the
/// script sees.
pub(crate) async fn script_endpoint(
    link: &RunLink<'_>,
    plan: &EndpointPlan,
    meter: &super::budget::BudgetMeter,
    script: &Slug,
    endpoint: &str,
    tool: &str,
    args: Value,
) -> Result<Value, Value> {
    use super::error_object::refusal;
    let Some((exec, spec, started)) = link.run else {
        return Err(refusal(
            "unsupported",
            "endpoint() is only available inside a run",
        ));
    };
    let not_declared = || {
        refusal(
            "not_declared",
            &format!("endpoint {endpoint:?} is not in this script's `endpoints` manifest"),
        )
    };
    let slug: Slug = endpoint.parse().map_err(|_| not_declared())?;
    if !plan
        .script_endpoints
        .get(script)
        .is_some_and(|m| m.contains(&slug))
    {
        return Err(not_declared());
    }
    let nested = plan.nested.get(&slug).ok_or_else(not_declared)?;
    if let Some(refused) = draft_refusal(plan, &slug) {
        return Err(refusal("draft_call_denied", &refused));
    }
    let personal_script = plan
        .scripts
        .get(script)
        .is_some_and(|s| s.scope != Scope::Space);
    if personal_script
        && nested.scope == Scope::Space
        && !crate::authz::owner_may_call(&spec.who, &slug)
    {
        return Err(refusal(
            "endpoint_denied",
            &format!("the script's owner may not call endpoint {endpoint:?}"),
        ));
    }
    let Some(target) = nested.visible_tool(tool, &spec.who) else {
        return Err(refusal(
            "unknown_tool",
            &format!("endpoint {endpoint:?} has no tool {tool:?}"),
        ));
    };
    if plan.script_reads_only(script)
        && nested.target_access(&target.target) == crate::model::Access::Write
    {
        return Err(super::error_object::read_only_refusal(&format!(
            "tool {tool:?} of endpoint {endpoint:?}"
        )));
    }
    if meter.reserve_calls(1).is_err() {
        return Err(refusal(
            "budget_exceeded",
            "endpoint(): the run's call budget is exhausted",
        ));
    }
    let child = ChildCall {
        plan: Arc::clone(nested),
        tool: tool.to_owned(),
        args,
        channel: RunChannel::Script,
        budgets: meter.remaining(),
        // An explicit call with its own arguments: `event()` is `()` there.
        trigger: None,
    };
    let result = match exec.run_child(spec, started, link, child).await {
        Ok(r) => r,
        Err(e) => return Err(refusal("internal", &e.to_string())),
    };
    if let Some(axis) = meter.charge(result.usage) {
        return Err(refusal(
            "budget_exceeded",
            &format!(
                "endpoint(): the child run overran the run's {} budget",
                axis.as_str()
            ),
        ));
    }
    if result.succeeded() {
        return Ok(result.value.unwrap_or(Value::Null));
    }
    Err(serde_json::json!({
        "kind": "run_failed",
        "message": result.error.unwrap_or_else(|| "the endpoint run failed".to_owned()),
        "status": null,
        "run_id": result.run_id,
        "run_status": result.status,
        "outcome": result.outcome,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(status: RunState) -> RunResult {
        RunResult {
            run_id: uuid::Uuid::nil(),
            status,
            outcome: Some(RunOutcome::Error),
            value: None,
            error: Some("x".into()),
            failure: None,
            calls: Vec::new(),
            usage: Default::default(),
            exec: None,
            error_kind: None,
        }
    }

    fn with_kind(status: RunState, kind: &str) -> RunResult {
        RunResult {
            error_kind: Some(kind.into()),
            ..result(status)
        }
    }

    fn tolerated() -> crate::runtime::partial::BatchEntry {
        crate::runtime::partial::BatchEntry {
            index: 0,
            name: "a".into(),
            outcome: crate::runtime::partial::ItemOutcome::NotAttempted(
                crate::runtime::budget::BudgetAxis::Calls,
            ),
        }
    }

    #[test]
    fn a_nested_failure_carries_the_childs_own_kind() {
        for kind in [
            "missing_var",
            "runtime",
            "output_schema_violation",
            "unknown_tool",
            "write_not_marked",
            "draft_call_denied",
        ] {
            assert_eq!(child_kind(&with_kind(RunState::Failed, kind)), kind);
        }
        // Its own kind wins over a call it tolerated, and over how it ended.
        let over_call = RunResult {
            calls: vec![tolerated()],
            ..with_kind(RunState::Failed, "output_schema_violation")
        };
        assert_eq!(child_kind(&over_call), "output_schema_violation");
        assert_eq!(
            child_kind(&with_kind(RunState::Expired, "runner_lost")),
            "runner_lost"
        );
        assert_eq!(child_kind(&result(RunState::Failed)), "nested_failed");
    }

    #[test]
    fn a_stopped_child_reports_how_it_ended_over_a_tolerated_call() {
        for (status, kind) in [
            (RunState::TimedOut, "timeout"),
            (RunState::Cancelled, "cancelled"),
            (RunState::Interrupted, "interrupted"),
            (RunState::Expired, "expired"),
        ] {
            let r = RunResult {
                calls: vec![tolerated()],
                ..result(status)
            };
            assert_eq!(child_kind(&r), kind);
        }
        // A failed child with no kind of its own names its first failed call.
        let failed = RunResult {
            calls: vec![tolerated()],
            ..result(RunState::Failed)
        };
        assert_eq!(child_kind(&failed), "budget_exceeded");
    }
}
