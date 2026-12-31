//! [`RunnerExecutor`]: a command's job handed to a runner daemon over its lease (roadmap Fáze 6,
//! R6/T4/T5) — the server's only backend since Rozhodnutí 6/O1.
//!
//! 1. A personal job while personal runners are off fails `runners_disabled` at once.
//! 2. The job waits in the hub's FIFO queue for an eligible runner with a free slot, at most its
//!    `queue_ttl` (then `Expired`; there is no fallback to the server).
//! 3. The run goes `queued → dispatched` on the lease (`RunStore::lease`), the `lease` frame is
//!    sent — the only frame a credential travels in (I4).
//! 4. `started` → `running` (the caller's `started`), `setup` → the step's end on the run's
//!    inputs (`RunStore::record_setup_step`, issue #51), `event` → live output, `finish` → the
//!    result, a lost lease → `Interrupted` (a setup step still running then is recorded
//!    `interrupted`, as on a cancel: [`SetupWriter`]); a session's messages go out as `input` frames to the
//!    lease's runner and its `turn` frames come back (Fáze 8); an agent's `memory` frames go to
//!    the run's memory and their acks back out as `memory_ack` frames, in order (issue #65).
//! 5. Dropping the future (Stop, the watchdog, a parent) sends `cancel` and frees the slot
//!    ([`LeaseGuard`]); a late frame for the lease is then `unknown_lease`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::oneshot;

use crate::command::Captured;
use crate::runner::Hub;
use crate::runner::hub::LeaseMsg;
use crate::runner::protocol::{JobResult, ServerFrame, StreamResult};
use crate::store::RunStore;

use super::setup_writer::SetupWriter;
use super::{ExecOutcome, Finished, Job, JobExecutor, OutputLine};

pub struct RunnerExecutor {
    hub: Arc<Hub>,
    runs: RunStore,
    lease_ttl: Duration,
    personal: bool,
    /// The k8s pool is configured (`SY_K8S_NAMESPACE`, Fáze 9).
    k8s: bool,
}

impl RunnerExecutor {
    pub fn new(hub: Arc<Hub>, runs: RunStore, cfg: &crate::runner::RunnerConfig) -> Self {
        Self {
            hub,
            runs,
            lease_ttl: cfg.lease_ttl,
            personal: cfg.personal,
            k8s: cfg.k8s.is_some(),
        }
    }
}

/// Takes the job out of the queue if it is still waiting when this goes.
struct QueueGuard<'a>(&'a Hub, u64);

impl Drop for QueueGuard<'_> {
    fn drop(&mut self) {
        self.0.dequeue(self.1);
    }
}

/// Frees the lease when the job's future goes; unless it finished, its runner gets `cancel`.
struct LeaseGuard<'a> {
    hub: &'a Hub,
    lease: uuid::Uuid,
    done: bool,
}

impl Drop for LeaseGuard<'_> {
    fn drop(&mut self) {
        self.hub.release(self.lease, !self.done);
    }
}

fn captured(s: StreamResult) -> Captured {
    Captured {
        kept: s.text.into_bytes(),
        total: s.bytes,
    }
}

/// A runner's `finish` as the core sees it.
fn outcome(result: JobResult, queued: Duration, runner: crate::exec::RunnerRef) -> ExecOutcome {
    match result {
        JobResult::SpawnFailed { message } => ExecOutcome::SpawnFailed(message),
        JobResult::Exited {
            exit_code,
            signal,
            timed_out,
            duration_ms,
            queued_ms,
            stdout,
            stderr,
            result,
            state,
            agent,
        } => ExecOutcome::Finished(Finished {
            exit_code,
            signal,
            timed_out,
            stdout: captured(stdout),
            stderr: captured(stderr),
            duration: Duration::from_millis(duration_ms),
            queued: queued + Duration::from_millis(queued_ms),
            runner: Some(runner),
            result: result.map(captured),
            state: state.map(captured),
            agent,
            // The runner masked what it added before it sent anything.
            masks: Vec::new(),
        }),
        JobResult::SetupFailed {
            step,
            exit_code,
            timed_out,
            message,
            duration_ms,
            queued_ms,
            stdout,
            stderr,
        } => ExecOutcome::SetupFailed {
            step,
            message,
            finished: Finished {
                exit_code,
                timed_out,
                stdout: captured(stdout),
                stderr: captured(stderr),
                duration: Duration::from_millis(duration_ms),
                queued: queued + Duration::from_millis(queued_ms),
                runner: Some(runner),
                ..Finished::default()
            },
        },
    }
}

#[async_trait::async_trait]
impl JobExecutor for RunnerExecutor {
    async fn execute(&self, job: Job, started: oneshot::Sender<()>) -> ExecOutcome {
        if !self.personal && !job.placement.scope.is_space() {
            return ExecOutcome::SpawnFailed(
                "runners_disabled: personal runners are turned off (SY_PERSONAL_RUNNERS)".into(),
            );
        }
        if job.placement.image.is_some() && !self.k8s {
            return ExecOutcome::SpawnFailed(
                "k8s_disabled: a job with runner.image runs on the k8s pool, which is not \
                 configured (SY_K8S_NAMESPACE)"
                    .into(),
            );
        }
        let waiting = Instant::now();
        let (wid, rx) = self.hub.enqueue(job.placement.clone());
        let queue = QueueGuard(&self.hub, wid);
        let mut assigned = match tokio::time::timeout(job.queue_ttl, rx).await {
            Err(_) => return ExecOutcome::Expired,
            Ok(Err(_)) => return ExecOutcome::SpawnFailed("the runner hub closed".into()),
            Ok(Ok(a)) => a,
        };
        drop(queue);
        let queued = waiting.elapsed();
        let runner = assigned.runner.clone();
        let mut guard = LeaseGuard {
            hub: &self.hub,
            lease: runner.lease,
            done: false,
        };
        let expires = chrono::Utc::now()
            + chrono::Duration::from_std(self.lease_ttl)
                .unwrap_or_else(|_| chrono::Duration::zero());
        match self
            .runs
            .lease(
                job.run_id,
                (runner.id, &runner.name, runner.job.as_deref()),
                runner.lease,
                expires,
            )
            .await
        {
            Ok(true) => {}
            Ok(false) => {
                return ExecOutcome::SpawnFailed(
                    "the run is no longer waiting for a runner".into(),
                );
            }
            Err(e) => return ExecOutcome::SpawnFailed(format!("recording the lease: {e}")),
        }
        let frame = ServerFrame::Lease {
            lease: runner.lease,
            run_id: job.run_id,
            name: job.name.clone(),
            setup: job.setup.clone(),
            main: job.main.clone(),
            mask: job.mask.clone(),
            max_duration_ms: job.max_duration.as_millis() as u64,
            max_output_bytes: job.max_output_bytes as u64,
            image: job.placement.image.clone(),
        };
        if !self.hub.send(runner.id, frame) {
            // The runner was ended while the lease was being recorded (a revoke kicks it before
            // the run row says `dispatched`): the hub queued the reason; report that one.
            let kind = match assigned.msgs.try_recv() {
                Ok(LeaseMsg::Lost(kind)) => kind,
                _ => "runner_lost",
            };
            return ExecOutcome::Interrupted {
                kind,
                runner: Some(runner),
            };
        }
        let mut started = Some(started);
        let mut job = job;
        let (mut input, turns) = match job.session.take() {
            Some(io) => (Some(io.input), Some(io.turns)),
            None => (None, None),
        };
        let (memory, mut acks) = match job.memory.take() {
            Some(io) => (Some(io.syncs), Some(io.acks)),
            None => (None, None),
        };
        let mut input_seq = 0;
        let mut setup = SetupWriter::spawn(self.runs.clone(), job.run_id, job.setup.len());
        let ended = loop {
            let next = async {
                match input.as_mut() {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            };
            let ack = async {
                match acks.as_mut() {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            };
            let msg = tokio::select! {
                msg = assigned.msgs.recv() => msg,
                ack = ack => {
                    match ack {
                        // Only to the runner holding the lease, in the order of its syncs. One
                        // lost here (the runner reconnecting) is not buffered: the runner sends
                        // the unanswered sync again and `MemoryServer` replays this ack.
                        Some(ack) => {
                            let frame = ServerFrame::MemoryAck { lease: runner.lease, ack };
                            if !self.hub.send_lease(runner.lease, frame) {
                                tracing::warn!(run_id = %job.run_id, "a memory ack found no runner; the runner will ask again");
                            }
                        }
                        None => acks = None,
                    }
                    continue;
                }
                text = next => {
                    match text {
                        // Only to the runner holding the lease (`Hub::send_input`).
                        Some(text) => {
                            input_seq += 1;
                            if !self.hub.send_input(runner.lease, input_seq, text) {
                                tracing::warn!(run_id = %job.run_id, "a session message found no runner");
                            }
                        }
                        None => input = None,
                    }
                    continue;
                }
            };
            let Some(msg) = msg else {
                setup.interrupted();
                break ExecOutcome::Interrupted {
                    kind: "runner_lost",
                    runner: Some(runner),
                };
            };
            match msg {
                LeaseMsg::Started => {
                    setup.started();
                    if let Some(tx) = started.take() {
                        let _ = tx.send(());
                    }
                }
                LeaseMsg::Event { stream, line } => {
                    if let Some(lines) = &job.lines {
                        forward(lines, OutputLine { stream, line }).await;
                    }
                }
                LeaseMsg::Setup(report) => setup.send(report),
                LeaseMsg::Turn(report) => {
                    if let Some(tx) = &turns {
                        let _ = tx.send(report).await;
                    }
                }
                LeaseMsg::Memory(sync) => match &memory {
                    Some(tx) => {
                        let _ = tx.send(sync);
                    }
                    None => {
                        tracing::warn!(run_id = %job.run_id, "a memory sync for a job without memory; dropped");
                    }
                },
                LeaseMsg::Finish(result) => {
                    guard.done = true;
                    break outcome(result, queued, runner);
                }
                LeaseMsg::Lost(kind) => {
                    guard.done = true;
                    setup.interrupted();
                    break ExecOutcome::Interrupted {
                        kind,
                        runner: Some(runner),
                    };
                }
            }
        };
        // Every step's result is on the run before its outcome is.
        setup.flush().await;
        ended
    }

    async fn shutdown(&self) {
        self.hub.cancel_all();
    }
}

/// Hands one output line to the run's writer. The chat (and its input) is the session's record:
/// it waits for the writer, as the daemon's own send does; raw output may drop under a burst.
async fn forward(lines: &tokio::sync::mpsc::Sender<OutputLine>, out: OutputLine) {
    if matches!(out.stream, super::Stream::Chat | super::Stream::Input) {
        let _ = lines.send(out).await;
    } else {
        let _ = lines.try_send(out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::Stream;

    fn line(stream: Stream, text: &str) -> OutputLine {
        OutputLine {
            stream,
            line: text.into(),
        }
    }

    #[tokio::test]
    async fn chat_waits_for_the_writer_and_raw_output_drops() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        forward(&tx, line(Stream::Stdout, "a")).await;
        forward(&tx, line(Stream::Stderr, "dropped")).await;
        let chat = tokio::spawn(async move {
            forward(&tx, line(Stream::Chat, "c")).await;
            forward(&tx, line(Stream::Input, "i")).await;
        });
        let mut got = Vec::new();
        while let Some(l) = rx.recv().await {
            got.push(l.line);
        }
        assert!(chat.await.is_ok());
        assert_eq!(got, ["a", "c", "i"]);
    }
}
