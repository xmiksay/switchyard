//! `agent(name, #{prompt?, skill?, vars?})` and `agent_status(id)` from a script (roadmap Fáze 7,
//! design §10). `agent()` starts a **detached** run of an agent the script's `agents` manifest
//! names (I1) and returns its id at once — the script never waits for it, and stopping the script
//! does not stop the agent. It costs one call of the script's budget and is a write (a hook is not
//! retried after it), refused before anything is written by the agent's own limits
//! (`agent_busy`, `daily_budget_exceeded`). `agent_status(id)` reads such a run without blocking:
//! `Ok(#{run_id, status, outcome, result, error: #{kind, message}, cost_usd})`, only for runs of
//! the manifest's agents in the script's scope — any other id is `Err(not_found)`. A session's
//! run adds the session's state, and `agent_send()` writes into it (Fáze 8,
//! `script_agent_send`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::model::Slug;
use crate::resolve::EndpointPlan;
use crate::store::{RunChannel, RunTargetKind, RunVisibility};

use super::body::WRITE_NOT_MARKED;
use super::budget::BudgetMeter;
use super::error_object::{read_only_refusal, refusal};
use super::run::{ParentRun, RunLink, RunSpec};
use crate::script::bridge::AgentOp;

/// A detached run's parent link never cuts it short.
const DETACHED: Duration = Duration::from_secs(7 * 24 * 3600);

pub(crate) async fn serve(
    link: &RunLink<'_>,
    plan: &EndpointPlan,
    meter: &BudgetMeter,
    script: &Slug,
    op: AgentOp,
) -> Result<Value, Value> {
    // An agent is always a write (issue #52): a script declared `read` neither starts one nor
    // writes into a session (one it started while it was still declared `write`).
    if plan.script_reads_only(script) {
        match &op {
            AgentOp::Start { agent, .. } => {
                return Err(read_only_refusal(&format!("agent {agent:?}")));
            }
            AgentOp::Send { session_id, .. } => {
                return Err(read_only_refusal(&format!(
                    "agent_send() into session {session_id:?}"
                )));
            }
            AgentOp::Status { .. } => {}
        }
    }
    match op {
        AgentOp::Start { agent, args } => start(link, plan, meter, script, &agent, args).await,
        AgentOp::Status { run_id } => status(link, plan, script, &run_id).await,
        AgentOp::Send { session_id, text } => {
            super::script_agent_send::send(link, plan, meter, script, &session_id, &text).await
        }
    }
}

pub(super) fn manifest_has(plan: &EndpointPlan, script: &Slug, agent: &Slug) -> bool {
    plan.script_agents
        .get(script)
        .is_some_and(|m| m.contains(agent))
}

async fn start(
    link: &RunLink<'_>,
    plan: &EndpointPlan,
    meter: &BudgetMeter,
    script: &Slug,
    agent: &str,
    args: Value,
) -> Result<Value, Value> {
    let Some((exec, spec, _)) = link.run else {
        return Err(refusal(
            "unsupported",
            "agent() is only available inside a run",
        ));
    };
    let Some(runs) = exec.runs.clone() else {
        return Err(refusal(
            "unsupported",
            "agent() is not available in this process",
        ));
    };
    let not_declared = || {
        refusal(
            "not_declared",
            &format!("agent {agent:?} is not in this script's `agents` manifest"),
        )
    };
    let slug: Slug = agent.parse().map_err(|_| not_declared())?;
    if !manifest_has(plan, script, &slug) {
        return Err(not_declared());
    }
    let package = plan.agent_plans.get(&slug).ok_or_else(not_declared)?;
    if plan.draft.is_some() {
        return Err(refusal(
            "draft_call_denied",
            "agent() does not start an agent from a draft run",
        ));
    }
    if let Err(e) = super::agent::parse_args(&args) {
        return Err(refusal("invalid_args", &e));
    }
    let planned = package.agents.get(&slug).ok_or_else(not_declared)?;
    if meter.reserve_calls(1).is_err() {
        return Err(refusal(
            "budget_exceeded",
            "agent(): the run's call budget is exhausted",
        ));
    }
    if let Err((kind, message)) = exec.agent_limits(planned, spec.caller.user_id, None).await {
        return Err(refusal(kind, &message));
    }
    // Starting an agent is a write: a hook delivery is not retried past it (R3/T7).
    if link.mark_write().await.is_err() {
        return Err(refusal("write_not_marked", WRITE_NOT_MARKED));
    }
    let child = RunSpec {
        plan: Arc::clone(package),
        tool: slug.as_str().to_owned(),
        args,
        who: spec.who.clone(),
        caller: spec.caller.clone(),
        delegation: crate::credential::Delegation::None,
        channel: RunChannel::Script,
        parent: Some(ParentRun {
            id: link.run_id,
            deadline: Instant::now() + DETACHED,
            lineage: Vec::new(),
            budgets: Default::default(),
            ancestors: Vec::new(),
        }),
        trigger: None,
    };
    // A run started from inside a run: launched from a task of its own, so the compiler never has
    // to prove `Send` through the recursion (this run's body may be a script calling `agent()`).
    let launch = runs.launch_detached(Arc::new(exec.clone()), child);
    match launch
        .await
        .map_err(|e| refusal("internal", &e.to_string()))?
    {
        Ok(handle) => Ok(Value::String(handle.id().to_string())),
        Err(e) => Err(refusal("internal", &e.to_string())),
    }
}

async fn status(
    link: &RunLink<'_>,
    plan: &EndpointPlan,
    script: &Slug,
    run_id: &str,
) -> Result<Value, Value> {
    let not_found = || {
        refusal(
            "not_found",
            &format!("no agent run {run_id:?} of this script's agents"),
        )
    };
    let Some((exec, _, _)) = link.run else {
        return Err(refusal(
            "unsupported",
            "agent_status() is only available inside a run",
        ));
    };
    let id: uuid::Uuid = run_id.parse().map_err(|_| not_found())?;
    let runs = exec.stores().run();
    let (detail, _) = runs
        .get(&RunVisibility::All, id)
        .await
        .map_err(|e| refusal("internal", &e.to_string()))?
        .ok_or_else(not_found)?;
    let s = &detail.summary;
    if s.target_kind != RunTargetKind::Agent
        || s.scope != plan.scope
        || !manifest_has(plan, script, &s.target_slug)
    {
        return Err(not_found());
    }
    let cost = runs
        .cost_of(id)
        .await
        .map_err(|e| refusal("internal", &e.to_string()))?;
    let error = detail
        .exec
        .as_ref()
        .and_then(|e| e.get("error_kind"))
        .map(|kind| {
            let message = detail
                .errors
                .as_ref()
                .and_then(|e| e.as_array())
                .and_then(|a| a.iter().find_map(|x| x.get("message").cloned()))
                .unwrap_or(Value::Null);
            json!({"kind": kind, "message": message})
        });
    let mut out = json!({
        "run_id": id.to_string(),
        "status": crate::store::state_to_str(s.status),
        "outcome": s.outcome.map(crate::store::outcome_to_str),
        "result": detail.output_redacted,
        "error": error,
        "cost_usd": cost,
    });
    super::script_agent_send::session_fields(link, id, &mut out).await?;
    Ok(out)
}
