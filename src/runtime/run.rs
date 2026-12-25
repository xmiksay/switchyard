//! One run, start to finish (roadmap 2d): [`Executor::start`] writes the `running` row,
//! [`Executor::drive`] executes the body under the watchdog (`deadline_at`) and a cancel signal
//! and finishes the row — whatever happened, the row ends in a terminal state. A body stopped by
//! either is dropped mid-way: the bridge closes and a Rune VM ends at its next host call or on
//! its instruction budget (as with the script's own wall clock); a child run left behind is ended
//! with its parent's state. Its own calls still in flight are recorded ([`super::inflight`]).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use chrono::Utc;
use serde_json::{Value, json};
use tokio::sync::watch;
use uuid::Uuid;

use crate::authz::Principal;
use crate::credential::Delegation;
use crate::model::Slug;
use crate::resolve::EndpointPlan;
use crate::resolve::plan::ToolTarget;
use crate::script::{RunScriptError, ScriptHost, StateAccess, run_script};
use crate::store::{RunCaller, RunChannel, RunOutcome, RunState};

use super::budget::BudgetMeter;
use super::credentials::RunCredentials;
use super::dispatch::{CallName, DispatchContext};
use super::fanout::ConcurrencyLimits;
use super::inflight::{self, InFlight, InFlightCall};
use super::partial::{BatchEntry, run_batch};
use super::recorder::{self, RunStart};
use super::registry::{RunEvent, RunEvents};
use super::{Executor, ExecutorError, RunResult, batch_outcome, entry_error_string};

/// Everything a run needs from whoever starts it.
#[derive(Debug, Clone)]
pub struct RunSpec {
    pub plan: Arc<EndpointPlan>,
    /// The tool's name on `plan` (aliases applied).
    pub tool: String,
    pub args: Value,
    /// Who the run acts for: a nested endpoint's or `endpoint()`'s rights are checked on it.
    pub who: Principal,
    pub caller: RunCaller,
    pub delegation: Delegation,
    pub channel: RunChannel,
    pub parent: Option<ParentRun>,
    /// The hook delivery or schedule firing the run serves (Fáze 3): what `event()` returns. A
    /// nested tool's child inherits it (nesting is transparent); an `endpoint()` child does not.
    pub trigger: Option<TriggerEvent>,
}

/// What a trigger hands its run.
#[derive(Debug, Clone)]
pub struct TriggerEvent {
    /// `hook_deliveries.id` / `schedule_firings.id` (`runs.trigger_event_id`).
    pub id: Uuid,
    /// The script's `event()`.
    pub event: Arc<Value>,
}

/// A child run's link to its parent (a nested tool, an `endpoint()` call).
#[derive(Debug, Clone)]
pub struct ParentRun {
    pub id: Uuid,
    /// A child never outlives its parent's watchdog.
    pub deadline: Instant,
    /// The parent's own lineage plus the parent's endpoint, when that is a space one (O3).
    pub lineage: Vec<Slug>,
    /// Folded into the child's own budgets (a nested tool's are the parent endpoint's too).
    pub budgets: crate::model::Budgets,
    /// Every run above this one, root first — a write anywhere marks them all (T7).
    pub ancestors: Vec<Uuid>,
}

/// A started run: its row exists and its clock runs.
pub struct Started {
    pub id: Uuid,
    pub(super) meter: BudgetMeter,
    deadline: Instant,
    started: Instant,
}

impl Started {
    pub fn deadline(&self) -> Instant {
        self.deadline
    }
}

/// What a running script's host shares with the run it belongs to: the audit sink every call
/// lands in (kept even if the body is dropped by a cancel), the live event stream, and what a
/// child run needs.
pub struct RunLink<'a> {
    pub run_id: Uuid,
    pub audit: &'a Mutex<Vec<BatchEntry>>,
    /// Calls sent whose outcome is not in `audit` yet.
    pub in_flight: &'a InFlight,
    pub events: Option<Arc<RunEvents>>,
    /// What a child run (`endpoint()`) starts from.
    pub(crate) run: Option<(&'a Executor, &'a RunSpec, &'a Started)>,
    /// This run already marked its first write.
    pub(crate) wrote: AtomicBool,
}

impl RunLink<'_> {
    /// Before the first dispatch of a `write` api_call (sent or not, its effect is unknown):
    /// stamps `first_write_at` on this run and every ancestor, and waits for it, so the mark
    /// survives a crash right after the send. A hook delivery is never retried past it (T7).
    /// `state_*` writes do not count (Rozhodnutí 3/O4).
    pub async fn mark_write(&self) {
        if self.wrote.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some((exec, spec, started)) = self.run else {
            return;
        };
        let mut ids = spec
            .parent
            .as_ref()
            .map(|p| p.ancestors.clone())
            .unwrap_or_default();
        ids.push(started.id);
        if let Err(e) = exec.stores.run().mark_write(&ids).await {
            tracing::error!(error = %e, run_id = %started.id, "marking the first write failed");
        }
    }

    /// Publishes `entries` (already re-indexed onto the run's `seq`) as `call` events.
    pub fn publish_calls(&self, entries: &[BatchEntry]) {
        let Some(events) = &self.events else {
            return;
        };
        for e in entries {
            events.publish(RunEvent::call(self.run_id, e));
        }
    }
}

/// What the body of a run produced.
pub(super) struct Body {
    pub(super) outcome: RunOutcome,
    pub(super) value: Option<Value>,
    pub(super) error: Option<String>,
    pub(super) failure: Option<crate::script::ScriptFailure>,
}

enum Ended {
    Done(Body),
    Stopped(RunState),
}

impl Executor {
    /// Writes the run's `running` row. Fails only for an unknown tool or a store error.
    pub async fn start(&self, spec: &RunSpec) -> Result<Started, ExecutorError> {
        let tool = spec
            .plan
            .tool(&spec.tool)
            .ok_or_else(|| ExecutorError::ToolNotFound {
                name: spec.tool.clone(),
            })?;
        let budgets = match &spec.parent {
            Some(parent) => crate::model::Budgets::fold(tool.budgets, parent.budgets),
            None => tool.budgets,
        };
        let now = Instant::now();
        let limit = budgets
            .wall_clock
            .map_or(self.max_duration, |w| w.min(self.max_duration));
        let mut deadline = now + limit;
        if let Some(parent) = &spec.parent {
            deadline = deadline.min(parent.deadline);
        }
        let meter = BudgetMeter::new(budgets);
        let remaining = chrono::Duration::from_std(deadline.saturating_duration_since(now))
            .unwrap_or_else(|_| chrono::Duration::zero());
        let new = recorder::new_run(RunStart {
            plan: &spec.plan,
            tool,
            caller: &spec.caller,
            delegation: &spec.delegation,
            args: spec.args.clone(),
            execution_start: meter.execution_start(),
            parent_run_id: spec.parent.as_ref().map(|p| p.id),
            channel: spec.channel,
            review_lineage: spec
                .parent
                .as_ref()
                .map(|p| p.lineage.clone())
                .unwrap_or_default(),
            deadline_at: Utc::now() + remaining,
            trigger_event_id: spec.trigger.as_ref().map(|t| t.id),
        });
        let id = self
            .stores
            .run()
            .start(&new)
            .await
            .map_err(ExecutorError::Record)?;
        Ok(Started {
            id,
            meter,
            deadline,
            started: now,
        })
    }

    /// Starts and drives a run inline, with no cancel and no event stream (the CLI, tests).
    pub async fn run(&self, spec: RunSpec) -> Result<RunResult, ExecutorError> {
        let started = self.start(&spec).await?;
        let (_keep, cancel) = watch::channel(false);
        Ok(self.drive(spec, started, cancel, None).await)
    }

    /// Executes a started run to its end — success, failure, `cancel` or the watchdog — and
    /// finishes its row. A failure to write the finish is logged; the result is still returned.
    pub async fn drive(
        &self,
        spec: RunSpec,
        started: Started,
        cancel: watch::Receiver<bool>,
        events: Option<Arc<RunEvents>>,
    ) -> RunResult {
        let (audit, in_flight) = (Mutex::new(Vec::new()), InFlight::default());
        let link = RunLink {
            run_id: started.id,
            audit: &audit,
            in_flight: &in_flight,
            events,
            run: Some((self, &spec, &started)),
            wrote: AtomicBool::new(false),
        };
        let ended = tokio::select! {
            body = self.body(&spec, &started, &link) => Ended::Done(body),
            _ = cancelled(cancel) => Ended::Stopped(RunState::Cancelled),
            _ = tokio::time::sleep_until(tokio::time::Instant::from_std(started.deadline)) => {
                Ended::Stopped(RunState::TimedOut)
            }
        };
        let calls = audit.into_inner().unwrap_or_default();
        let mut stopped_in_flight = Vec::new();
        let (status, outcome, body, extra) = match ended {
            Ended::Done(body) => (
                RunState::of_outcome(body.outcome),
                Some(body.outcome),
                Some(body),
                None,
            ),
            Ended::Stopped(state) => {
                let (kind, message, outcome) = match state {
                    RunState::TimedOut => (
                        "timeout",
                        "the run passed its deadline (max_duration)",
                        Some(RunOutcome::Timeout),
                    ),
                    _ => ("cancelled", "the run was cancelled", None),
                };
                // Children whose futures were just dropped end with their parent.
                if let Err(e) = self
                    .stores
                    .run()
                    .finish_descendants(started.id, state)
                    .await
                {
                    tracing::error!(error = %e, run_id = %started.id, "ending child runs failed");
                }
                let next_seq = calls.iter().map(|e| e.index + 1).max().unwrap_or(0);
                stopped_in_flight = inflight::rows(&in_flight.take(), next_seq, kind);
                let extra = json!({"kind": kind, "message": message});
                (state, outcome, None, Some(extra))
            }
        };
        let value = body.as_ref().and_then(|b| b.value.clone());
        let (finish, mut rows) = recorder::run_finish(
            status,
            outcome,
            value.clone(),
            &calls,
            &started.meter,
            Some(started.started.elapsed()),
            extra.clone(),
        );
        rows.extend(stopped_in_flight);
        if let Err(e) = self.stores.run().finish(started.id, &finish, &rows).await {
            tracing::error!(error = %e, run_id = %started.id, "finishing the run failed");
        }
        let (error, failure) = match body {
            Some(b) => (b.error, b.failure),
            None => (
                extra.and_then(|e| e["message"].as_str().map(str::to_owned)),
                None,
            ),
        };
        RunResult {
            run_id: started.id,
            status,
            outcome,
            value,
            error,
            failure,
            calls,
            usage: started.meter.usage(),
        }
    }

    async fn body(&self, spec: &RunSpec, started: &Started, link: &RunLink<'_>) -> Body {
        let plan = &*spec.plan;
        let Some(tool) = plan.tool(&spec.tool) else {
            return Body::error(RunOutcome::Error, format!("unknown tool {:?}", spec.tool));
        };
        let credentials = RunCredentials::new(
            Arc::clone(&self.minter),
            Some(self.stores.clone()),
            spec.delegation.clone(),
        );
        let ctx = DispatchContext {
            pool: &self.pool,
            policy: &self.policy,
            credentials: &credentials,
            max_redirects: self.max_redirects,
        };
        let limits = ConcurrencyLimits::build(plan, tool.budgets.max_concurrency);
        let meter = &started.meter;
        match &tool.target {
            ToolTarget::Script(script_slug) => {
                let Some(script) = plan.scripts.get(script_slug) else {
                    return Body::error(
                        RunOutcome::Error,
                        format!(
                            "tool {:?} names a script that is not on this endpoint's plan",
                            spec.tool
                        ),
                    );
                };
                let host = ScriptHost {
                    engine: Arc::clone(&self.engine),
                    plan,
                    ctx: &ctx,
                    limits: &limits,
                    meter,
                    state: Some(StateAccess {
                        store: self.stores.state(),
                        scope: plan.scope,
                        layer: plan.draft.as_ref().map(|d| d.layer),
                        limits: self.state_limits,
                    }),
                    link: Some(link),
                };
                let run = run_script(&host, script_slug, script, spec.args.clone()).await;
                match run.outcome {
                    Ok(value) => Body {
                        outcome: RunOutcome::Ok,
                        value: Some(value),
                        error: None,
                        failure: None,
                    },
                    Err(e) => Body {
                        outcome: RunOutcome::Error,
                        value: None,
                        error: Some(e.to_string()),
                        failure: Some(script_failure(e)),
                    },
                }
            }
            ToolTarget::Method { .. } => {
                let name = CallName::Tool(spec.tool.clone());
                let resolved = super::dispatch::resolve(plan, None, &name);
                if let Ok((_, m)) = &resolved
                    && m.api_call.access == crate::model::Access::Write
                {
                    link.mark_write().await;
                }
                let marked =
                    resolved.map(|(i, m)| link.in_flight.begin(vec![InFlightCall::of(i, m)]));
                let batch = run_batch(
                    plan,
                    &ctx,
                    &limits,
                    meter,
                    None,
                    vec![(name, spec.args.clone())],
                )
                .await;
                if let Ok(mut sink) = link.audit.lock() {
                    sink.extend(batch.entries.iter().cloned());
                }
                if let Ok(key) = marked {
                    link.in_flight.end(key);
                }
                link.publish_calls(&batch.entries);
                let outcome = batch_outcome(batch.status);
                let first = batch.entries.first();
                Body {
                    outcome,
                    value: first
                        .and_then(|e| e.outcome.dispatch_outcome())
                        .map(|o| o.value.clone()),
                    error: (outcome != RunOutcome::Ok)
                        .then(|| first.map(entry_error_string))
                        .flatten(),
                    failure: None,
                }
            }
            ToolTarget::Nested {
                endpoint,
                tool: inner,
            } => {
                self.nested_tool(spec, started, link, tool, endpoint, inner)
                    .await
            }
        }
    }
}

impl Body {
    pub(super) fn error(outcome: RunOutcome, message: String) -> Self {
        Body {
            outcome,
            value: None,
            error: Some(message),
            failure: None,
        }
    }
}

fn script_failure(err: RunScriptError) -> crate::script::ScriptFailure {
    match err {
        RunScriptError::Args(e) => crate::script::ScriptFailure::runtime(format!("arguments: {e}")),
        RunScriptError::Script(f) => f,
    }
}

/// Resolves once `rx` reads `true`; never, if its sender is gone without one.
async fn cancelled(mut rx: watch::Receiver<bool>) {
    loop {
        if *rx.borrow_and_update() {
            return;
        }
        if rx.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}
