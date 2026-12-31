//! The [`Executor`] — the single entry point shared by the MCP data plane, the HTTP API
//! (`/api/v1`), test runs and the CLI. A run is a row from its start (roadmap 2d): [`run`] starts
//! it, executes its body under the watchdog and a cancel signal, and finishes it; a server runs
//! it in a task of the [`registry`], so it outlives the request that started it.
//!
//! The module is laid out exactly along the seams the plan calls out:
//! - [`budget`] — I6's dynamic half: atomic counters + deadline, built from the plan's already-
//!   folded [`crate::model::Budgets`] before any engine or client exists.
//! - [`dispatch`] — I1's runtime enforcement: the only path in the crate that can reach
//!   `http::send`.
//! - [`fanout`] — runs a batch concurrently without ever letting completion order leak into the
//!   result (fan-out results stay in input order, `run_calls.seq`).
//! - [`partial`] — the partial-failure envelope built on top of the above three.
//! - [`snapshot`]/[`recorder`] — what gets persisted, and how it's redacted first.
//!
//! Rune scripting ([`crate::script`]) builds on the same two integration points:
//! `dispatch::dispatch` (with `caller_script: Some(script)`) and `partial::run_batch`, which a
//! script's `api()`/`api_many()` bindings reach through [`crate::script::bridge`] — both are
//! `pub` and take no Rune type. A script's whole run shares one [`budget::BudgetMeter`]/
//! [`fanout::ConcurrencyLimits`] pair across every `api()`/`api_many()` call it makes
//! ([`crate::script::run_script`] builds them once and threads them through), and
//! [`crate::script::bridge`] re-indexes each batch's locally-0-based [`partial::BatchEntry::index`]
//! onto one run-wide, monotonic `run_calls.seq` before the entries reach [`recorder::record`],
//! since a script run can make more than one batch's worth of calls.

pub mod agent;
mod agent_args;
mod agent_memory;
mod agent_result;
pub mod agent_session;
pub mod agent_session_resume;
pub mod agent_session_send;
pub(crate) mod body;
pub mod budget;
pub(crate) mod child;
mod command;
mod command_output;
mod command_state;
pub mod credentials;
pub mod dispatch;
pub mod error_object;
pub mod fanout;
pub mod inflight;
pub(crate) mod job_result;
mod link;
mod minter;
pub mod partial;
pub mod recorder;
pub mod registry;
pub mod run;
mod run_inputs;
pub(crate) mod script_agent;
mod script_agent_send;
pub(crate) mod script_command;
mod setup;
pub mod snapshot;

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use thiserror::Error;
use uuid::Uuid;

use crate::http::{SsrfPolicy, UpstreamPool};
use crate::model::StateLimits;
use crate::script::{ScriptEngine, ScriptFailure};
use crate::store::{RunOutcome, RunState, StoreError, Stores};

use budget::BudgetAxis;
use credentials::Minter;
use partial::{BatchEntry, BatchStatus};

#[cfg(test)]
pub(crate) use command_output::Received;
pub use registry::{RunEvent, RunEvents, RunHandle, RunRegistry};
pub use run::{ParentRun, RunLink, RunSpec, TriggerEvent};

/// The account gate (`server::principal::load_principal`) for a user who is not on a request:
/// the author of a message the server continues a session for (Fáze 8). `Ok(None)`: the
/// account may not act now.
pub type AccountGate = Arc<
    dyn Fn(
            Uuid,
        )
            -> futures::future::BoxFuture<'static, anyhow::Result<Option<crate::authz::Principal>>>
        + Send
        + Sync,
>;

/// Errors that keep a run from starting at all — an unknown tool name, or its `runs` row could
/// not be written. Everything after the start (bad arguments, upstream failure, a budget trip, a
/// cancel, the watchdog) is folded into a [`RunResult`] with a terminal status instead, per
/// "one bad call never hard-fails a run".
#[derive(Debug, Error)]
pub enum ExecutorError {
    #[error("tool {name:?} is not defined on this endpoint")]
    ToolNotFound { name: String },
    #[error("recording the run: {0}")]
    Record(StoreError),
}

/// What a finished run hands back to its caller: its terminal state and outcome, the value (or
/// why there is none), a script's structured failure, and every upstream call it made (input
/// order) — so a test run needs no pipeline of its own.
#[derive(Debug, Clone)]
pub struct RunResult {
    pub run_id: Uuid,
    pub status: RunState,
    /// `None` for a run that never came to an outcome (cancelled).
    pub outcome: Option<RunOutcome>,
    pub value: Option<Value>,
    /// Populated whenever the run did not succeed: the single failed item's message, the
    /// script's failure message, or why the run was stopped.
    pub error: Option<String>,
    pub failure: Option<ScriptFailure>,
    pub calls: Vec<BatchEntry>,
    /// What the run's meter counted — a child charges it to its `endpoint()` caller.
    pub usage: budget::Usage,
    /// What a command's process did (`runs.exec`, Fáze 4).
    pub exec: Option<Value>,
    /// The kind of the run's own run-level `errors[]` entry (`Body::run_level_error`, or how a
    /// stopped run ended): `None` when it succeeded, or when its error is one of its calls'.
    pub error_kind: Option<String>,
}

impl RunResult {
    pub fn succeeded(&self) -> bool {
        self.outcome == Some(RunOutcome::Ok)
    }
}

/// Maps a batch's outcome to a [`RunOutcome`]. The plan pins down budget *mechanics* precisely
/// but not this taxonomy; see `runtime::partial`'s module docs for the judgment call this
/// encodes: a mid-batch budget trip with at least one success is `Partial` (the plan's own
/// wording), a budget trip that wiped out an entire batch is `BudgetExceeded`/`Timeout`, and a
/// batch that failed for ordinary (non-budget) reasons with zero successes is `Error`.
pub fn batch_outcome(status: BatchStatus) -> RunOutcome {
    match status {
        BatchStatus::Ok => RunOutcome::Ok,
        BatchStatus::Partial => RunOutcome::Partial,
        BatchStatus::AllFailedOnBudget(BudgetAxis::WallClock) => RunOutcome::Timeout,
        BatchStatus::AllFailedOnBudget(_) => RunOutcome::BudgetExceeded,
        BatchStatus::AllFailed => RunOutcome::Error,
    }
}

/// The default server-side watchdog (`SY_RUN_MAX_DURATION`).
pub const DEFAULT_MAX_DURATION: Duration = Duration::from_secs(300);

/// The single entry point shared by the MCP data plane, the HTTP API, test runs and the CLI.
/// [`run`] holds the run itself (start, body, finish); [`registry`] the in-process task that
/// owns one and outlives the request that started it. Cheap to clone (handles and settings): a
/// detached run (a script's `agent()`) gets its own.
#[derive(Clone)]
pub struct Executor {
    stores: Stores,
    pool: Arc<UpstreamPool>,
    policy: SsrfPolicy,
    max_redirects: u8,
    state_limits: StateLimits,
    engine: Arc<dyn ScriptEngine>,
    minter: Arc<Minter>,
    max_duration: Duration,
    /// Where commands' processes run (Fáze 4) and the operator's ceilings over them.
    commands: Arc<dyn crate::exec::JobExecutor>,
    command_cfg: crate::exec::CommandConfig,
    /// Added to a command's window so a runner's slow `finish` is not cut by the watchdog (the
    /// lease TTL, Fáze 6).
    lease_slack: Duration,
    /// Added to the window of a job with an image: a k8s pod may take this long to start
    /// (`SY_K8S_START_TIMEOUT_SECS`, Fáze 9).
    k8s_start: Duration,
    /// `SY_AGENT_*` (Fáze 7).
    agent_cfg: crate::agent::config::AgentConfig,
    /// The run registry, for runs this one starts detached (a script's `agent()`, Fáze 7).
    runs: Option<Arc<registry::RunRegistry>>,
    /// Without it (the CLI) the server never continues a session on a message's behalf.
    account_gate: Option<AccountGate>,
}

impl Executor {
    pub fn new(stores: Stores, pool: Arc<UpstreamPool>, policy: SsrfPolicy) -> Self {
        Self {
            stores,
            pool,
            policy,
            max_redirects: 5,
            state_limits: StateLimits::default(),
            engine: crate::script::default_engine(),
            minter: Arc::new(Minter::offline()),
            max_duration: DEFAULT_MAX_DURATION,
            commands: Arc::new(crate::exec::NoCommands),
            command_cfg: Default::default(),
            lease_slack: Duration::ZERO,
            k8s_start: Duration::ZERO,
            agent_cfg: Default::default(),
            runs: None,
            account_gate: None,
        }
    }

    /// The server's agent ceilings (`SY_AGENT_*`).
    pub fn with_agents(mut self, cfg: crate::agent::config::AgentConfig) -> Self {
        self.agent_cfg = cfg;
        self
    }

    /// The registry detached runs (a script's `agent()`) are launched in; without it `agent()`
    /// is `unsupported` (the CLI).
    pub fn with_runs(mut self, runs: Arc<registry::RunRegistry>) -> Self {
        self.runs = Some(runs);
        self
    }

    /// How a queued message's author is checked when the server continues a session for it.
    pub fn with_account_gate(mut self, gate: AccountGate) -> Self {
        self.account_gate = Some(gate);
        self
    }

    /// The process's command backend (the server's: its runners) and the `SY_COMMAND_*`
    /// ceilings; `lease_slack` is the runners' lease TTL. Without it a command fails to start
    /// ([`crate::exec::NoCommands`]).
    pub fn with_commands(
        mut self,
        commands: Arc<dyn crate::exec::JobExecutor>,
        cfg: crate::exec::CommandConfig,
        lease_slack: Duration,
    ) -> Self {
        self.commands = commands;
        self.command_cfg = cfg;
        self.lease_slack = lease_slack;
        self
    }

    /// How long a k8s pod may take to start (Fáze 9): a job with an image gets it on its window.
    pub fn with_k8s_start(mut self, start: Duration) -> Self {
        self.k8s_start = start;
        self
    }

    /// The start allowance of a job's window: a k8s pod's, for a job with an image.
    pub(crate) fn k8s_start(&self, image: bool) -> Duration {
        if image {
            self.k8s_start
        } else {
            Duration::ZERO
        }
    }

    /// The process's minter (token cache, token endpoints, caller tokens); without one, only
    /// `none` and `token` authorizations work.
    pub fn with_minter(mut self, minter: Arc<Minter>) -> Self {
        self.minter = minter;
        self
    }

    /// The operator's `SY_STATE_*` ceilings for scripts' state operations; defaults otherwise.
    pub fn with_state_limits(mut self, limits: StateLimits) -> Self {
        self.state_limits = limits;
        self
    }

    /// The watchdog: no run lives longer than this, whatever its `wall_clock` (design §4, R2d/T8).
    pub fn with_max_duration(mut self, max: Duration) -> Self {
        self.max_duration = max;
        self
    }

    pub fn stores(&self) -> &Stores {
        &self.stores
    }
}

pub(crate) fn entry_error_string(entry: &partial::BatchEntry) -> String {
    match &entry.outcome {
        partial::ItemOutcome::Ok(_) => String::new(),
        partial::ItemOutcome::Failed(e) => e.to_string(),
        partial::ItemOutcome::NotAttempted(axis) => format!("budget exceeded: {axis:?}"),
        partial::ItemOutcome::BudgetCut(axis, _) => format!("budget exceeded: {axis:?}"),
    }
}

/// A generous stand-in for "no run-level wall-clock opinion" — shared by `partial::run_batch`'s
/// own fallback so a run with no `Budgets::wall_clock` still gets *some* finite per-call deadline
/// to hand `http::send` (whose `SendParams::deadline` field is mandatory). The api_call's/
/// service's own `timeout_ms` remains the tighter, real-world bound in that case.
pub(crate) const NO_WALL_CLOCK_BUDGET_FALLBACK: Duration = Duration::from_secs(3600);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_status_mapping_matches_the_documented_judgment_call() {
        assert_eq!(batch_outcome(BatchStatus::Ok), RunOutcome::Ok);
        assert_eq!(batch_outcome(BatchStatus::Partial), RunOutcome::Partial);
        assert_eq!(
            batch_outcome(BatchStatus::AllFailedOnBudget(BudgetAxis::WallClock)),
            RunOutcome::Timeout
        );
        assert_eq!(
            batch_outcome(BatchStatus::AllFailedOnBudget(BudgetAxis::Calls)),
            RunOutcome::BudgetExceeded
        );
        assert_eq!(batch_outcome(BatchStatus::AllFailed), RunOutcome::Error);
    }
}
