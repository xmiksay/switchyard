//! Running a job's processes behind one seam, [`JobExecutor`] (roadmap Fáze 4, 6, 7):
//! [`RunnerExecutor`] hands the job to a runner daemon over its lease — the only backend of the
//! server since Fáze 6 (Rozhodnutí 6/O1) — and the daemon runs it with [`LocalExecutor`]; a
//! k8s Job (Fáze 9) is no second backend: the k8s pool is a runner of the hub whose leases a
//! launcher turns into Jobs (`k8s::pool`). A job (Fáze 7) is its setup steps
//! (`checkout`, `run`) and one main process — a command's script or an agent. The queue belongs
//! to the backend, and a cancel is a drop: dropping the future of [`JobExecutor::execute`] kills
//! whatever it started (on a runner: a `cancel` frame).
//!
//! What the core hands a backend is already decided: the exact argv (`command::render`: the
//! shell and the script), the environments (parameters, static values and credentials, nothing
//! of the host's own), the limits, and which variables the output must be masked against. The
//! core masks again after the backend returns, always (`command::output::finish`).

pub mod checkout;
mod config;
mod local;
mod local_memory;
pub mod local_session;
mod local_steps;
mod process;
mod reader;
pub mod runner;
mod setup_writer;
pub mod shim;
mod workspace;
mod ws_fs;

use std::collections::BTreeSet;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use crate::command::Captured;
use crate::model::Scope;
use crate::runner::protocol::{
    AgentReport, JobMain, MemoryAck, MemorySync, SetupReport, SetupStep, TurnReport,
};

pub use config::CommandConfig;
pub use local::LocalExecutor;
pub(crate) use reader::charge;
pub use reader::{MAX_LINE_BYTES, MAX_RECEIVED_LINE_BYTES};
pub use runner::RunnerExecutor;
#[cfg(test)]
pub(crate) use workspace::TestDir;
pub use workspace::{SESSION_GONE, Workspace};

/// Where a job may run (a runner backend reads it): the package's scope and its selector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    pub scope: Scope,
    pub labels: BTreeSet<String>,
    /// Only this runner (a session's continuation, where its workspace lies — Fáze 8).
    pub runner: Option<Uuid>,
    /// A k8s Job of this image (Fáze 9): only the k8s pool takes it, and it takes nothing else.
    pub image: Option<String>,
}

/// One stream of a process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stream {
    Stdout,
    Stderr,
    /// One stream-json line of an agent's CLI (Fáze 7).
    Agent,
    /// One `agent::chat::ChatItem` of an agent's run (Fáze 8, the runner maps it).
    Chat,
    /// One message into a session, as a `ChatItem::User` — written by the server only.
    Input,
}

impl Stream {
    /// The `run_events.stream` value.
    pub fn as_str(self) -> &'static str {
        match self {
            Stream::Stdout => "stdout",
            Stream::Stderr => "stderr",
            Stream::Agent => "agent",
            Stream::Chat => "chat",
            Stream::Input => "input",
        }
    }
}

/// One line of live output, neither masked nor cut yet: whoever hands it on masks and cuts it
/// with `command::output::mask_line`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputLine {
    pub stream: Stream,
    pub line: String,
}

/// One job to run: setup steps, then the main process, in one workspace.
pub struct Job {
    pub run_id: Uuid,
    /// The command's or agent's slug (`SY_COMMAND` / `SY_AGENT`, the lease).
    pub name: String,
    pub setup: Vec<SetupStep>,
    pub main: JobMain,
    /// Setup and main together, from the start of the first process.
    pub max_duration: Duration,
    /// How long the job may wait for capacity before it is [`ExecOutcome::Expired`].
    pub queue_ttl: Duration,
    /// Per stream, after masking (also `$SY_RESULT` and `$SY_STATE`).
    pub max_output_bytes: usize,
    /// Variables (of any `env` in the job) whose values the output must never show.
    pub mask: BTreeSet<String>,
    pub placement: Placement,
    /// Live output, line by line, if someone shows it.
    pub lines: Option<mpsc::Sender<OutputLine>>,
    /// A session agent's messages in and turns out (Fáze 8).
    pub session: Option<SessionIo>,
    /// How each setup step ended, as it ends (the daemon's `setup` frames, issue #51).
    pub setup_reports: Option<mpsc::UnboundedSender<SetupReport>>,
    /// An agent's memory syncs and their acks (issue #65).
    pub memory: Option<MemoryIo>,
}

/// The two channels of a running session (Fáze 8).
pub struct SessionIo {
    /// Messages for the process's stdin, one at a time.
    pub input: mpsc::Receiver<String>,
    /// Each turn's end.
    pub turns: mpsc::Sender<TurnReport>,
}

/// The two channels of an agent's memory (issue #65), as whoever holds the job sees them: the
/// syncs of changed files go out, one ack per sync comes back, in order. Unbounded on purpose:
/// both ends await each other (the server's executor hands a sync on and sends acks out of one
/// loop), so a bounded pair could stall on itself; a run's syncs are few.
pub struct MemoryIo {
    pub syncs: mpsc::UnboundedSender<MemorySync>,
    pub acks: mpsc::UnboundedReceiver<MemoryAck>,
}

impl Job {
    /// The values the output is masked against: every masked variable of every `env`.
    pub fn mask_values(&self) -> Vec<String> {
        let envs = self
            .setup
            .iter()
            .map(SetupStep::env)
            .chain(std::iter::once(self.main.env()));
        let mut out: Vec<String> = Vec::new();
        for env in envs {
            for (k, v) in env {
                if self.mask.contains(k) && !v.is_empty() && !out.contains(v) {
                    out.push(v.clone());
                }
            }
        }
        out
    }
}

/// How many bytes of a stream a backend must keep so masking can still see a whole secret that
/// starts before the cut at `max`.
pub fn keep_for(max: usize, secrets: &[String]) -> usize {
    let s: Vec<&[u8]> = secrets.iter().map(|s| s.as_bytes()).collect();
    Captured::keep_for(max, &s)
}

/// The runner a job ran on, as `runs.exec` records it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunnerRef {
    pub id: Uuid,
    pub name: String,
    pub lease: Uuid,
    /// The k8s Job it ran in (Fáze 9; the runner is then the k8s pool).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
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
    /// Setup step `step` failed (exit ≠ 0, timeout, spawn); the main process never started.
    /// `step == setup.len()` (one past the last step) is the agent's workspace preparation
    /// after the steps, its message starting `preparing the workspace:`.
    SetupFailed {
        step: u32,
        message: String,
        finished: Finished,
    },
}

/// A process that ran (the main one; or, in [`ExecOutcome::SetupFailed`], the failing step).
#[derive(Default)]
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
    /// `$SY_RESULT` as written (`None`: not written).
    pub result: Option<Captured>,
    /// `$SY_STATE` as written (`None`: not written).
    pub state: Option<Captured>,
    /// What an agent's runtime saw.
    pub agent: Option<AgentReport>,
    /// Every secret the executor masked its live lines with, those it added itself too (a
    /// checkout's git header, the operator's Claude credential): whoever sends or records the
    /// streams masks them all — the lease's own mask cannot know the added ones.
    pub masks: Vec<String>,
}

/// By hand: `masks` are raw secrets, so only their count is printed.
impl std::fmt::Debug for Finished {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Finished")
            .field("exit_code", &self.exit_code)
            .field("signal", &self.signal)
            .field("timed_out", &self.timed_out)
            .field("stdout", &self.stdout)
            .field("stderr", &self.stderr)
            .field("duration", &self.duration)
            .field("queued", &self.queued)
            .field("runner", &self.runner)
            .field("result", &self.result)
            .field("state", &self.state)
            .field("agent", &self.agent)
            .field("masks", &format_args!("[redacted; {}]", self.masks.len()))
            .finish()
    }
}

/// The seam (design §11). One method: wait for capacity (at most `job.queue_ttl`), send on
/// `started` once the first process is about to start, run the job to its end. Dropping the
/// returned future kills the job.
#[async_trait::async_trait]
pub trait JobExecutor: Send + Sync {
    async fn execute(&self, job: Job, started: oneshot::Sender<()>) -> ExecOutcome;

    /// Stops everything this backend runs (shutdown).
    async fn shutdown(&self) {}
}

/// The backend of a process that does not run commands (the CLI): every job fails before
/// anything starts. Only `serve` reaches runners, so a command never runs anywhere else.
pub struct NoCommands;

#[async_trait::async_trait]
impl JobExecutor for NoCommands {
    async fn execute(&self, _job: Job, _started: oneshot::Sender<()>) -> ExecOutcome {
        ExecOutcome::SpawnFailed(
            "this process does not run commands; run it through the server".to_owned(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_prints_a_mask() {
        let f = Finished {
            masks: vec!["hunter2-secret".to_owned(), "ghp_token".to_owned()],
            ..Finished::default()
        };
        let printed = format!("{:?}", ExecOutcome::Finished(f));
        assert!(
            !printed.contains("hunter2") && !printed.contains("ghp_"),
            "{printed}"
        );
        assert!(printed.contains("masks: [redacted; 2]"), "{printed}");
    }
}
