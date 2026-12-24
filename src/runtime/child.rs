//! Child runs (roadmap 2d, O3): a nested endpoint's tool called through its parent, and a
//! script's `endpoint()` call. The parent's run records what it handed over and got back; the
//! child's records the calls — under the parent's watchdog, in the same task, and in the same
//! event stream. Rights (O1/O2): nesting inside an approved space endpoint, and a manifest of an
//! approved space script, are definer rights; a personal endpoint or script reaching a space one
//! is checked on its owner's `call` every time; a draft follows B1.

use std::sync::Arc;

use serde_json::Value;
use tokio::sync::watch;

use crate::model::{Budgets, Scope, Slug};
use crate::resolve::EndpointPlan;
use crate::resolve::draft::DraftEndpoint;
use crate::resolve::plan::PlannedTool;
use crate::store::{RunChannel, RunOutcome};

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
        if parent_spec.plan.scope == Scope::Space {
            lineage.push(parent_spec.plan.slug.clone());
        }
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
            }),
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
        let Some(nested) = plan.nested.get(endpoint) else {
            return Body::error(
                RunOutcome::Error,
                format!(
                    "nested endpoint {:?} is not on this plan",
                    endpoint.as_str()
                ),
            );
        };
        // Defence in depth: every entry point already filtered on the same gate.
        if !tool
            .gate
            .iter()
            .all(|e| crate::authz::owner_may_call(&spec.who, e))
        {
            return Body::error(RunOutcome::Denied, format!("unknown tool {:?}", tool.name));
        }
        if let Some(refusal) = draft_refusal(plan, endpoint) {
            return Body::error(RunOutcome::Denied, refusal);
        }
        let child = ChildCall {
            plan: Arc::clone(nested),
            tool: inner.to_owned(),
            args: spec.args.clone(),
            channel: RunChannel::Nested,
            budgets: tool.budgets,
        };
        match self.run_child(spec, started, link, child).await {
            Ok(r) => Body {
                outcome: r.outcome.unwrap_or(RunOutcome::Error),
                value: r.value,
                error: r.error,
                failure: r.failure,
            },
            Err(e) => Body::error(RunOutcome::Error, e.to_string()),
        }
    }
}

/// What a child run is started with.
pub(crate) struct ChildCall {
    pub plan: Arc<EndpointPlan>,
    pub tool: String,
    pub args: Value,
    pub channel: RunChannel,
    pub budgets: Budgets,
}

/// B1 for a draft reaching an approved endpoint its author may not call.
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
