//! Running a command's process (roadmap Fáze 4) behind one seam, [`CommandExecutor`]: today
//! [`LocalExecutor`] runs it on the server; a runner daemon (Fáze 6) and a Kubernetes Job (Fáze 9)
//! are the next implementations, and agents' setup steps (Fáze 7) reuse it. The queue belongs to
//! the backend (the server's capacity is not a runner's), and a cancel is a drop: dropping the
//! future of [`CommandExecutor::execute`] kills whatever it started.
//!
//! What the core hands a backend is already decided: the exact argv (`command::render`), the
//! environment (static values and `env_from` credentials, nothing of the server's own), the
//! limits, and the secrets the output must be masked against. The core masks again after the
//! backend returns, always (`command::output::finish`).

mod config;
mod local;
pub mod shim;

use std::collections::BTreeMap;
use std::time::Duration;

use tokio::sync::oneshot;
use uuid::Uuid;

use crate::command::Captured;
use crate::secret::Secret;

pub use config::CommandConfig;
pub use local::LocalExecutor;

/// One process to run.
pub struct CommandJob {
    pub run_id: Uuid,
    /// `argv[0]` is the absolute path executed — no `PATH` lookup, no shell.
    pub argv: Vec<String>,
    /// Set over the backend's minimal base (`PATH`, `HOME`, `TMPDIR`, `LANG`): the command's
    /// static `env`, then its `env_from` credentials.
    pub env: BTreeMap<String, Secret>,
    /// From the start of the process, not of the run.
    pub max_duration: Duration,
    /// How long the job may wait for a free slot before it is [`ExecOutcome::Expired`].
    pub queue_ttl: Duration,
    /// Per stream, after masking.
    pub max_output_bytes: usize,
    /// Every value the output must never show (the `env_from` credentials).
    pub mask: Vec<Secret>,
}

impl CommandJob {
    /// How many bytes of each stream a backend must keep so masking can still see a whole secret
    /// that starts before the cut.
    pub fn keep_bytes(&self) -> usize {
        let secrets: Vec<&[u8]> = self
            .mask
            .iter()
            .map(|s| s.expose_for_process().as_bytes())
            .collect();
        Captured::keep_for(self.max_output_bytes, &secrets)
    }
}

/// How a job ended.
#[derive(Debug)]
pub enum ExecOutcome {
    /// It waited `queue_ttl` without getting a slot; nothing was spawned.
    Expired,
    /// The process could not be started (the backend's own failure, not the program's).
    SpawnFailed(String),
    Finished(Finished),
}

/// A process that ran.
#[derive(Debug)]
pub struct Finished {
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    /// It was still running at `max_duration`: its process group got SIGTERM, then SIGKILL.
    pub timed_out: bool,
    /// Raw — the core masks and cuts it.
    pub stdout: Captured,
    pub stderr: Captured,
    pub duration: Duration,
    /// How long it waited for a slot.
    pub queued: Duration,
}

/// The seam (design §11). One method: wait for capacity (at most `job.queue_ttl`), send on
/// `started` once the process is about to start, run it to its end. Dropping the returned future
/// kills the job.
#[async_trait::async_trait]
pub trait CommandExecutor: Send + Sync {
    async fn execute(&self, job: CommandJob, started: oneshot::Sender<()>) -> ExecOutcome;

    /// Stops everything this backend runs (server shutdown).
    async fn shutdown(&self) {}
}

/// The backend of a process that does not run commands (the CLI): every job fails before
/// anything starts. Only `serve` owns the `SY_MAX_COMMANDS` slots, the workdir and a
/// non-dumpable process, so a command never runs anywhere else.
pub struct NoCommands;

#[async_trait::async_trait]
impl CommandExecutor for NoCommands {
    async fn execute(&self, _job: CommandJob, _started: oneshot::Sender<()>) -> ExecOutcome {
        ExecOutcome::SpawnFailed(
            "this process does not run commands; run it through the server".to_owned(),
        )
    }
}
