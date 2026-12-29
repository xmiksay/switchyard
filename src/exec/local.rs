//! [`LocalExecutor`]: jobs as processes of this host — the runner daemon's backend since Fáze 6
//! (the server runs no process, Rozhodnutí 6/O1).
//!
//! - **Queue:** a FIFO semaphore of `max_concurrent` slots (the runner's capacity); a job waits at
//!   most its `queue_ttl`, then it is `Expired` without spawning anything.
//! - **Workspace** (Fáze 7, [`Workspace`]): `{workdir}/{run_id}/{ws,home,.sy}`, removed with the
//!   job however it ends.
//! - **Setup** (Fáze 7): each step one process in `ws/` (`checkout`: `exec::checkout`; `run`: its
//!   shell lines); the first failing one ends the job [`ExecOutcome::SetupFailed`]. Then the main
//!   process: a command's script with `$SY_RESULT` (and `$SY_STATE`) in `.sy/`, read back
//!   afterwards; or an agent's CLI through the [`AgentRuntime`] (`with_agents`), whose stdout
//!   lines it observes. `max_duration` covers all of it; a `run` step has its own on top.
//! - **Processes:** `exec::process` (the `__exec` shim, own process group, TERM → grace → KILL).
//! - **Output:** each stream keeps the first `max_output_bytes` (+ the longest secret) across all
//!   processes; with `job.lines` every line is handed on live (an agent's stdout as stream
//!   `agent`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use tokio::sync::{Semaphore, mpsc, oneshot};

use super::local_session;
use super::local_steps::{append, report_step, report_unstarted, setup_failed, summary};
use super::process::{Live, Spawn, base_env, spawn};
use super::reader::Tap;
use super::shim::Limits;
use super::{
    CommandConfig, ExecOutcome, Job, JobExecutor, MAX_LINE_BYTES, OutputLine, Stream, Workspace,
    keep_for,
};
use crate::agent::runtime::{AgentRuntime, Observed};
use crate::command::{Captured, output};
use crate::runner::protocol::JobMain;

/// The `PATH` every process starts from; nothing of the runner's own environment is passed on.
pub(super) const BASE_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

/// A running session's workspace expires no sooner than this after its `max_duration`.
const SESSION_SLACK: Duration = Duration::from_secs(300);

pub struct LocalExecutor {
    pub(super) shim: PathBuf,
    pub(super) cfg: CommandConfig,
    slots: Arc<Semaphore>,
    pub(super) live: Live,
    agents: Option<Arc<dyn AgentRuntime>>,
}

impl LocalExecutor {
    pub fn new(cfg: CommandConfig) -> Self {
        let shim = cfg
            .shim
            .clone()
            .or_else(|| std::env::current_exe().ok())
            .unwrap_or_else(|| PathBuf::from("/proc/self/exe"));
        Self {
            shim,
            slots: Arc::new(Semaphore::new(cfg.max_concurrent)),
            cfg,
            live: Arc::default(),
            agents: None,
        }
    }

    /// Lets this executor run agent jobs (the daemon).
    pub fn with_agents(mut self, runtime: Arc<dyn AgentRuntime>) -> Self {
        self.agents = Some(runtime);
        self
    }

    fn limits(&self, max: Duration, address_space: u64) -> Limits {
        Limits {
            nofile: 1024,
            fsize: self.cfg.max_file_bytes,
            address_space,
            // A backstop under the wall clock, which is what normally ends a busy process.
            cpu_seconds: max.as_secs() + 5,
        }
    }

    fn tap(job: &Job, stream: Stream, keep: usize, secrets: &[String]) -> Option<Tap> {
        job.lines.clone().map(|tx| Tap {
            tx,
            stream,
            budget: job.max_output_bytes,
            keep,
            lossless: false,
            mask: secrets.to_vec(),
        })
    }

    async fn run(&self, job: Job, queued: Duration) -> ExecOutcome {
        let session = match &job.main {
            JobMain::Agent(a) => a.session.clone(),
            JobMain::Command { .. } => None,
        };
        let ws = match &session {
            Some(s) => Workspace::session(
                &self.cfg.workdir,
                s.session_id,
                s.resume.is_some(),
                SystemTime::now() + job.max_duration + SESSION_SLACK,
                Duration::from_millis(s.workspace_ttl_ms),
            ),
            None => Workspace::create(&self.cfg.workdir, job.run_id)
                .map_err(|e| format!("creating the working directory: {e}")),
        };
        let ws = match ws {
            Ok(ws) => ws,
            Err(message) => return ExecOutcome::SpawnFailed(message),
        };
        // A continuation's workspace is ready: its setup ran with the session's first run.
        let resumed = session.as_ref().is_some_and(|s| s.resume.is_some());
        let start = Instant::now();
        let deadline = start + job.max_duration;
        let mut secrets = job.mask_values();
        let base = base_env(&ws.home());
        let mut out = Captured::default();
        let mut err = Captured::default();
        for (i, step) in job.setup.iter().enumerate().filter(|_| !resumed) {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let step_start = Instant::now();
            let prepared = self.prepare_step(&ws, step, &base, &job);
            let (argv, env, cwd, max) = match prepared {
                Ok((argv, env, cwd, step_max, extra)) => {
                    secrets.extend(extra);
                    (argv, env, cwd, step_max.min(remaining))
                }
                Err(message) => {
                    report_unstarted(&job, i, step_start.elapsed());
                    return setup_failed(i, message, None, (out, err, &secrets), start, queued);
                }
            };
            let keep = keep_for(job.max_output_bytes, &secrets);
            let line_keep = keep_for(MAX_LINE_BYTES, &secrets);
            let ran = spawn(
                Spawn {
                    shim: &self.shim,
                    limits: self.limits(max, self.cfg.memory_bytes),
                    argv: &argv,
                    env: &env,
                    cwd: &cwd,
                    max_duration: max,
                    grace: self.cfg.grace,
                    keep,
                    stdout_tap: Self::tap(&job, Stream::Stdout, line_keep, &secrets),
                    stderr_tap: Self::tap(&job, Stream::Stderr, line_keep, &secrets),
                    stdin: None,
                },
                &self.live,
            )
            .await;
            let ran = match ran {
                Ok(r) => r,
                Err(message) => {
                    report_unstarted(&job, i, step_start.elapsed());
                    return setup_failed(i, message, None, (out, err, &secrets), start, queued);
                }
            };
            append(&mut out, &ran.stdout, keep);
            append(&mut err, &ran.stderr, keep);
            report_step(&job, i, &self.cfg.git, &cwd, &ran, step_start.elapsed()).await;
            if ran.timed_out || ran.exit_code != Some(0) {
                let message = if ran.timed_out {
                    format!("setup step {i} passed its time limit and was killed")
                } else {
                    format!("setup step {i} exited with {:?}", ran.exit_code)
                };
                let mut finished = summary((out, err, &secrets), start, queued);
                finished.exit_code = ran.exit_code;
                finished.signal = ran.signal;
                finished.timed_out = ran.timed_out;
                return ExecOutcome::SetupFailed {
                    step: i as u32,
                    message,
                    finished,
                };
            }
        }
        self.run_main(job, ws, base, secrets, out, err, start, deadline, queued)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_main(
        &self,
        job: Job,
        ws: Workspace,
        base: BTreeMap<String, String>,
        mut secrets: Vec<String>,
        mut out: Captured,
        mut err: Captured,
        start: Instant,
        deadline: Instant,
        queued: Duration,
    ) -> ExecOutcome {
        let mut job = job;
        let io = job.session.take();
        let mut env = base.clone();
        env.insert("SY_WORKSPACE".into(), ws.ws().display().to_string());
        let (argv, memory, agent) = match &job.main {
            JobMain::Command {
                argv,
                env: own,
                state_file,
            } => {
                env.extend(own.clone());
                env.insert("SY_RESULT".into(), ws.result_file().display().to_string());
                if *state_file {
                    env.insert("SY_STATE".into(), ws.state_file().display().to_string());
                }
                (argv.clone(), self.cfg.memory_bytes, None)
            }
            JobMain::Agent(a) => {
                let Some(rt) = self.agents.clone() else {
                    return ExecOutcome::SpawnFailed("this runner does not run agents".into());
                };
                match rt.prepare(a, &ws, base) {
                    Ok(p) => {
                        env = p.env;
                        secrets.extend(p.secrets);
                        (p.argv, self.cfg.agent_memory_bytes, Some(rt))
                    }
                    // The workspace could not be prepared (a job file through a symlink out
                    // of it, #60): a setup failure after the last step — `step` is
                    // `setup.len()`, the message says so — a continuation's too.
                    Err(e) => {
                        let step = job.setup.len();
                        let e = format!("preparing the workspace: {e}");
                        return setup_failed(step, e, None, (out, err, &secrets), start, queued);
                    }
                }
            }
        };
        let max = deadline.saturating_duration_since(Instant::now());
        let keep = keep_for(job.max_output_bytes, &secrets);
        let line_keep = keep_for(MAX_LINE_BYTES, &secrets);
        // An agent's stdout is stream-json: every line is observed (raw and scrubbed), whole up
        // to `max_output_bytes`, and only then handed on live, scrubbed — none may be dropped.
        let (obs_tx, mut obs_rx) = mpsc::channel::<OutputLine>(256);
        let stdout_tap = match &agent {
            Some(_) => Some(Tap {
                tx: obs_tx,
                stream: Stream::Agent,
                budget: usize::MAX,
                keep,
                lossless: true,
                mask: Vec::new(), // the observer scrubs each line of every secret
            }),
            None => {
                drop(obs_tx);
                Self::tap(&job, Stream::Stdout, line_keep, &secrets)
            }
        };
        let observed = Mutex::new(Observed::default());
        let conversation = match &job.main {
            JobMain::Agent(a) => a.session.as_ref().zip(agent.clone()).map(|(s, rt)| {
                local_session::Conversation::new(rt, a.prompt.clone(), io, s.idle_timeout_ms)
            }),
            JobMain::Command { .. } => None,
        };
        let (stdin, turn_tx, converse) = match conversation {
            Some(c) => {
                let (stdin, turn_tx, converse) = c.start();
                (Some(stdin), Some(turn_tx), Some(converse))
            }
            None => (None, None, None),
        };
        let converse = async {
            match converse {
                Some(c) => c.await,
                None => false,
            }
        };
        let observe = async {
            let turn_tx = turn_tx;
            let mut budget = job.max_output_bytes;
            let mut chat_budget = job.max_output_bytes;
            let scrub = output::Scrub::new(&secrets);
            while let Some(line) = obs_rx.recv().await {
                let Some(rt) = &agent else { continue };
                let masked = rt.scrub(&line.line, &scrub);
                let seen = match observed.lock() {
                    Ok(mut st) => rt.observe(&mut st, &line.line, &masked),
                    Err(_) => Default::default(),
                };
                if let (Some(turn), Some(tx)) = (seen.turn, &turn_tx) {
                    let _ = tx.send(turn).await;
                }
                let Some(tx) = &job.lines else { continue };
                if budget > 0 {
                    budget = budget.saturating_sub(masked.len() + 1);
                    let _ = tx.try_send(OutputLine {
                        stream: Stream::Agent,
                        line: masked,
                    });
                }
                // The chat is the run's transcript: lossless up to its own budget.
                for item in seen.chat {
                    let line = item.to_line();
                    if !super::charge(&mut chat_budget, line.len()) {
                        break;
                    }
                    let _ = tx
                        .send(OutputLine {
                            stream: Stream::Chat,
                            line,
                        })
                        .await;
                }
            }
        };
        let cwd = ws.ws();
        let process = spawn(
            Spawn {
                shim: &self.shim,
                limits: self.limits(max, memory),
                argv: &argv,
                env: &env,
                cwd: &cwd,
                max_duration: max,
                grace: self.cfg.grace,
                keep,
                stdout_tap,
                stderr_tap: Self::tap(&job, Stream::Stderr, line_keep, &secrets),
                stdin,
            },
            &self.live,
        );
        let (ran, (), idle_closed) = tokio::join!(process, observe, converse);
        let ran = match ran {
            Ok(r) => r,
            Err(e) => return ExecOutcome::SpawnFailed(e),
        };
        append(&mut out, &ran.stdout, keep);
        append(&mut err, &ran.stderr, keep);
        let mut finished = summary((out, err, &secrets), start, queued);
        finished.exit_code = ran.exit_code;
        finished.signal = ran.signal;
        finished.timed_out = ran.timed_out;
        finished.result = Workspace::read_capped(&ws.result_file(), keep);
        finished.state = Workspace::read_capped(&ws.state_file(), keep);
        if let Some(rt) = agent {
            let stderr = output::finish(&finished.stderr, job.max_output_bytes, &secrets).text;
            let st = observed.into_inner().unwrap_or_else(|p| p.into_inner());
            let mut report = rt.report(st, &stderr, &secrets);
            report.idle_closed = idle_closed;
            finished.agent = Some(report);
        }
        drop(ws);
        ExecOutcome::Finished(finished)
    }
}

#[async_trait::async_trait]
impl JobExecutor for LocalExecutor {
    async fn execute(&self, job: Job, started: oneshot::Sender<()>) -> ExecOutcome {
        let waiting = Instant::now();
        let permit = match tokio::time::timeout(
            job.queue_ttl,
            Arc::clone(&self.slots).acquire_owned(),
        )
        .await
        {
            Err(_) => return ExecOutcome::Expired,
            Ok(Err(_)) => return ExecOutcome::SpawnFailed("the executor is shut down".to_owned()),
            Ok(Ok(permit)) => permit,
        };
        let queued = waiting.elapsed();
        let _ = started.send(());
        let outcome = self.run(job, queued).await;
        drop(permit);
        outcome
    }

    async fn shutdown(&self) {
        self.slots.close();
        let groups: BTreeSet<i32> = self.live.lock().map(|g| g.clone()).unwrap_or_default();
        for pgid in &groups {
            let _ = killpg(Pid::from_raw(*pgid), Signal::SIGTERM);
        }
        if !groups.is_empty() {
            tokio::time::sleep(self.cfg.grace).await;
        }
        for pgid in groups {
            let _ = killpg(Pid::from_raw(pgid), Signal::SIGKILL);
        }
    }
}
