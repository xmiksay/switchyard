//! Running a command's process behind one seam, [`CommandExecutor`] (roadmap Fáze 4, Fáze 6):
//! [`RunnerExecutor`] hands the job to a runner daemon over its lease — the only backend of the
//! server since Fáze 6 (Rozhodnutí 6/O1) — and the daemon runs it with [`LocalExecutor`]; a
//! Kubernetes Job (Fáze 9) is the next implementation, and agents' setup steps (Fáze 7) reuse
//! it. The queue belongs to the backend, and a cancel is a drop: dropping the future of
//! [`CommandExecutor::execute`] kills whatever it started (on a runner: a `cancel` frame).
//!
//! What the core hands a backend is already decided: the exact argv (`command::render`: the
//! shell and the script), the environment (parameters, static values and `env_from`
//! credentials, nothing of the host's own), the limits, and which variables the output must be
//! masked against. The core masks again after the backend returns, always
//! (`command::output::finish`).

mod config;
mod local;
mod reader;
pub mod runner;
pub mod shim;

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use crate::command::Captured;
use crate::model::Scope;
use crate::secret::Secret;

pub use config::CommandConfig;
pub use local::LocalExecutor;
pub use reader::{MAX_LINE_BYTES, MAX_RECEIVED_LINE_BYTES};
pub use runner::RunnerExecutor;

/// Where a job may run (a runner backend reads it): the command's scope and its selector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    pub scope: Scope,
    pub labels: BTreeSet<String>,
}

/// One stream of a process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stream {
    Stdout,
    Stderr,
}

/// One line of live output, neither masked nor cut yet: whoever hands it on masks and cuts it
/// with `command::output::mask_line`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputLine {
    pub stream: Stream,
    pub line: String,
}

/// One process to run.
pub struct CommandJob {
    pub run_id: Uuid,
    /// The command's slug (`SY_COMMAND`, the lease).
    pub command: String,
    /// `argv[0]` is the absolute path executed — no `PATH` lookup.
    pub argv: Vec<String>,
    /// Set over the backend's minimal base (`PATH`, `HOME`, `TMPDIR`, `LANG`).
    pub env: BTreeMap<String, Secret>,
    /// From the start of the process, not of the run.
    pub max_duration: Duration,
    /// How long the job may wait for capacity before it is [`ExecOutcome::Expired`].
    pub queue_ttl: Duration,
    /// Per stream, after masking.
    pub max_output_bytes: usize,
    /// Variables of `env` whose values the output must never show (the `env_from` credentials).
    pub mask: BTreeSet<String>,
    pub placement: Placement,
    /// Live output, line by line, if someone shows it.
    pub lines: Option<mpsc::Sender<OutputLine>>,
}

impl CommandJob {
    /// The values the output is masked against.
    pub fn mask_values(&self) -> Vec<&Secret> {
        self.mask.iter().filter_map(|v| self.env.get(v)).collect()
    }

    /// How many bytes of each stream a backend must keep so masking can still see a whole secret
    /// that starts before the cut.
    pub fn keep_bytes(&self) -> usize {
        self.keep_for(self.max_output_bytes)
    }

    /// The same for one live line cut at [`MAX_LINE_BYTES`].
    pub fn keep_line_bytes(&self) -> usize {
        self.keep_for(MAX_LINE_BYTES)
    }

    fn keep_for(&self, max: usize) -> usize {
        let secrets: Vec<&[u8]> = self
            .mask_values()
            .iter()
            .map(|s| s.expose_for_process().as_bytes())
            .collect();
        Captured::keep_for(max, &secrets)
    }
}

/// The runner a job ran on, as `runs.exec` records it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunnerRef {
    pub id: Uuid,
    pub name: String,
    pub lease: Uuid,
}

/// How a job ended.
#[derive(Debug)]
pub enum ExecOutcome {
    /// It waited `queue_ttl` without getting capacity; nothing was spawned.
    Expired,
    /// The process could not be started (the backend's own failure, not the program's).
    SpawnFailed(String),
    /// Its runner went away mid-run (lost heartbeat, revoked): nobody knows how it ended.
    Interrupted {
        kind: &'static str,
        runner: Option<RunnerRef>,
    },
    Finished(Finished),
}

/// A process that ran.
#[derive(Debug)]
pub struct Finished {
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    /// It was still running at `max_duration`: its process group got SIGTERM, then SIGKILL.
    pub timed_out: bool,
    /// Raw (or masked by a runner) — the core masks and cuts it again.
    pub stdout: Captured,
    pub stderr: Captured,
    pub duration: Duration,
    /// How long it waited for capacity.
    pub queued: Duration,
    pub runner: Option<RunnerRef>,
}

/// The seam (design §11). One method: wait for capacity (at most `job.queue_ttl`), send on
/// `started` once the process is about to start, run it to its end. Dropping the returned future
/// kills the job.
#[async_trait::async_trait]
pub trait CommandExecutor: Send + Sync {
    async fn execute(&self, job: CommandJob, started: oneshot::Sender<()>) -> ExecOutcome;

    /// Stops everything this backend runs (shutdown).
    async fn shutdown(&self) {}
}

/// The backend of a process that does not run commands (the CLI): every job fails before
/// anything starts. Only `serve` reaches runners, so a command never runs anywhere else.
pub struct NoCommands;

#[async_trait::async_trait]
impl CommandExecutor for NoCommands {
    async fn execute(&self, _job: CommandJob, _started: oneshot::Sender<()>) -> ExecOutcome {
        ExecOutcome::SpawnFailed(
            "this process does not run commands; run it through the server".to_owned(),
        )
    }
}
