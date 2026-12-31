//! One run, start to finish (roadmap 2d): [`Executor::start`] writes the `running` row,
//! [`Executor::drive`] executes the body under the watchdog (`deadline_at`) and a cancel signal
//! and finishes the row — whatever happened, the row ends in a terminal state. A body stopped by
//! either is dropped mid-way: the bridge closes and a Rune VM ends at its next host call or on
//! its instruction budget (as with the script's own wall clock); a child run left behind is ended
//! with its parent's state. Its own calls still in flight are recorded ([`super::inflight`]).

use std::sync::atomic::AtomicBool;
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
use crate::store::{RunCaller, RunChannel, RunOutcome, RunState};

use super::budget::BudgetMeter;
use super::inflight::{self, InFlight};
pub use super::link::RunLink;
use super::recorder::{self, RunStart};
use super::registry::RunEvents;
use super::{Executor, ExecutorError, RunResult};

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
    /// The parent's own lineage plus the parent's endpoint, when that is a space one (R2d/O3).
    pub lineage: Vec<Slug>,
    /// Folded into the child's own budgets (a nested tool's are the parent endpoint's too).
    pub budgets: crate::model::Budgets,
    /// Every run above this one, root first — a write anywhere marks them all (R3/T7).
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

pub(super) use super::body::Body;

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
        // A command has its own window (Fáze 4), also behind a nested endpoint: its queue, its
        // run, the kill's grace — `SY_RUN_MAX_DURATION` is the scripts' watchdog, not its.
        let limit = self
            .command_window_of(&spec.plan, &tool.target)
            .unwrap_or_else(|| {
                budgets
                    .wall_clock
                    .map_or(self.max_duration, |w| w.min(self.max_duration))
            });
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
            Ended::Done(body) => {
                let status = body
                    .status
                    .unwrap_or_else(|| RunState::of_outcome(body.outcome));
                // An expired or interrupted run never came to an outcome (design §4).
                let reached = !matches!(status, RunState::Expired | RunState::Interrupted);
                let outcome = reached.then_some(body.outcome);
                let extra = body.run_level_error();
                (status, outcome, Some(body), extra)
            }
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
        let error_kind = extra
            .as_ref()
            .and_then(|e| e.get("kind"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let (mut finish, mut rows) = recorder::run_finish(
            status,
            outcome,
            value.clone(),
            &calls,
            &started.meter,
            Some(started.started.elapsed()),
            extra.clone(),
        );
        rows.extend(stopped_in_flight);
        finish.exec = body.as_ref().and_then(|b| b.exec.clone());
        if let Err(e) = self.stores.run().finish(started.id, &finish, &rows).await {
            tracing::error!(error = %e, run_id = %started.id, "finishing the run failed");
        }
        // A session's run ended: so did the session, for now (Fáze 8) — unless the idle
        // timeout caught a message, which continues it.
        let agent = spec.plan.tool(&spec.tool).map(|t| &t.target);
        if matches!(agent, Some(crate::resolve::plan::ToolTarget::Agent(_))) {
            match self.stores.agent_session().settle(Some(started.id)).await {
                Ok(settled) => {
                    for id in settled {
                        super::agent_session_resume::continue_queued(Arc::new(self.clone()), id)
                            .await;
                    }
                }
                Err(e) => {
                    tracing::error!(error = %e, run_id = %started.id, "settling the run's session failed");
                }
            }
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
            exec: finish.exec,
            error_kind,
        }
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
