//! One lease on the daemon (roadmap Fáze 6): the job runs through the local executor (the
//! `__exec` shim, its own process group and working directory, TERM → grace → KILL); `started`,
//! each setup step's end (`setup`, protocol v4), every output line (masked against the lease's `mask` variables, then cut) and `finish` (masked and cut,
//! `command::output::finish`) go back to the server. A `cancel` aborts the task: the dropped
//! future kills the process group. An agent with memory (issue #65, protocol v5) gets a
//! [`MemoryIo`]: the executor's watcher's syncs go out as `memory` frames (never dropped by the
//! queue, all before `finish`), the server's `memory_ack`s come back through [`memory_ack`].

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;
use uuid::Uuid;

use crate::command::{Captured, output};
use crate::exec::{ExecOutcome, Job, JobExecutor, LocalExecutor, MemoryIo, Placement, SessionIo};
use crate::model::Scope;
use crate::runner::protocol::{
    JobMain, JobResult, MemoryAck, MemorySync, RunnerFrame, SetupReport, SetupStep, StreamResult,
    TurnReport,
};

use super::queue::Queue;

/// A lease this daemon runs: its task, a session's stdin messages (Fáze 8) and an agent's memory
/// acks (issue #65).
pub struct RunningJob {
    task: AbortHandle,
    input: Option<mpsc::Sender<String>>,
    memory_acks: Option<mpsc::UnboundedSender<MemoryAck>>,
}

/// The leases this daemon runs right now.
pub type Running = Arc<Mutex<BTreeMap<Uuid, RunningJob>>>;

/// How many messages a session may have on their way to its stdin.
const INPUT_QUEUE: usize = 16;

pub struct Lease {
    pub lease: Uuid,
    pub run_id: Uuid,
    pub name: String,
    pub setup: Vec<SetupStep>,
    pub main: JobMain,
    pub mask: BTreeSet<String>,
    pub max_duration: Duration,
    pub max_output_bytes: usize,
}

pub fn ids(running: &Running) -> BTreeSet<Uuid> {
    running
        .lock()
        .map(|r| r.keys().copied().collect())
        .unwrap_or_default()
}

/// Starts a lease's job (a lease it already runs is ignored).
pub fn start(exec: Arc<LocalExecutor>, running: Running, out: Arc<Queue>, lease: Lease) {
    let id = lease.lease;
    let Ok(mut r) = running.lock() else { return };
    if r.contains_key(&id) {
        return;
    }
    let done = Arc::clone(&running);
    let is_session = matches!(&lease.main, JobMain::Agent(a) if a.session.is_some());
    let (input_tx, session) = if is_session {
        let (tx, rx) = mpsc::channel(INPUT_QUEUE);
        (Some(tx), Some(rx))
    } else {
        (None, None)
    };
    let with_memory = matches!(&lease.main, JobMain::Agent(a) if a.memory.is_some());
    let (memory_acks, memory) = if with_memory {
        let (syncs, sync_rx) = mpsc::unbounded_channel();
        let (ack_tx, acks) = mpsc::unbounded_channel();
        (Some(ack_tx), Some((MemoryIo { syncs, acks }, sync_rx)))
    } else {
        (None, None)
    };
    let task = tokio::spawn(async move {
        run(&exec, &out, lease, session, memory).await;
        if let Ok(mut r) = done.lock() {
            r.remove(&id);
        }
    });
    r.insert(
        id,
        RunningJob {
            task: task.abort_handle(),
            input: input_tx,
            memory_acks,
        },
    );
}

/// Hands one message to a session lease's stdin; a lease that is not a running session here
/// drops it (the server learns from its `finish`).
pub fn input(running: &Running, lease: Uuid, seq: u64, text: String) {
    let tx = running
        .lock()
        .ok()
        .and_then(|r| r.get(&lease).and_then(|j| j.input.clone()));
    match tx {
        Some(tx) => {
            if tx.try_send(text).is_err() {
                tracing::warn!(%lease, seq, "runner: a session message could not be queued");
            }
        }
        None => tracing::warn!(%lease, seq, "runner: input for a lease that is not a session here"),
    }
}

/// Hands a memory ack to a lease's watcher; one for a lease that is not an agent with memory
/// here is dropped.
pub fn memory_ack(running: &Running, lease: Uuid, ack: MemoryAck) {
    let tx = running
        .lock()
        .ok()
        .and_then(|r| r.get(&lease).and_then(|j| j.memory_acks.clone()));
    let seq = ack.seq;
    if tx.is_none_or(|tx| tx.send(ack).is_err()) {
        tracing::warn!(%lease, seq, "runner: a memory ack for a lease without memory here");
    }
}

/// Stops a lease's job; `false` when it does not run here.
pub fn cancel(running: &Running, lease: Uuid) -> bool {
    let handle = running.lock().ok().and_then(|mut r| r.remove(&lease));
    match handle {
        Some(h) => {
            h.task.abort();
            true
        }
        None => false,
    }
}

fn stream_result(o: output::Output) -> StreamResult {
    StreamResult {
        text: o.text,
        bytes: o.bytes,
        truncated: o.truncated,
    }
}

async fn run(
    exec: &LocalExecutor,
    out: &Queue,
    l: Lease,
    input: Option<mpsc::Receiver<String>>,
    memory: Option<(MemoryIo, mpsc::UnboundedReceiver<MemorySync>)>,
) {
    let (memory, mut memory_rx) = match memory {
        Some((io, rx)) => (Some(io), Some(rx)),
        None => (None, None),
    };
    let (lines_tx, mut lines_rx) = mpsc::channel(1024);
    let (turns_tx, mut turns_rx) = mpsc::channel::<TurnReport>(16);
    let (setup_tx, mut setup_rx) = mpsc::unbounded_channel::<SetupReport>();
    let session = input.map(|input| SessionIo {
        input,
        turns: turns_tx,
    });
    let job = Job {
        run_id: l.run_id,
        name: l.name,
        setup: l.setup,
        main: l.main,
        max_duration: l.max_duration,
        // The server hands out no more leases than the capacity: a slot is free at once.
        queue_ttl: Duration::from_secs(60),
        max_output_bytes: l.max_output_bytes,
        mask: l.mask,
        placement: Placement {
            scope: Scope::Space,
            labels: BTreeSet::new(),
            runner: None,
            image: None,
        },
        lines: Some(lines_tx),
        session,
        setup_reports: Some(setup_tx),
        memory,
    };
    // The lease's own credentials; the executor masks what it adds (a git header, the
    // operator's Claude login) out of live lines itself, and names it in `Finished::masks`.
    let secrets = job.mask_values();
    let lease = l.lease;
    let (started_tx, started_rx) = oneshot::channel();
    let notify = async {
        if started_rx.await.is_ok() {
            out.push(RunnerFrame::Started { lease });
        }
    };
    let forward = async {
        let mut seq = 0;
        while let Some(line) = lines_rx.recv().await {
            seq += 1;
            out.push(RunnerFrame::Event {
                lease,
                seq,
                stream: line.stream,
                line: output::mask_line(&line.line, crate::exec::MAX_LINE_BYTES, &secrets),
            });
        }
    };
    // The runtime builds a turn and the agent's report from lines it masked of every secret
    // (the lease's and the executor's own), `structured_output` included.
    let turns = async {
        while let Some(report) = turns_rx.recv().await {
            out.push(RunnerFrame::Turn { lease, report });
        }
    };
    // Numbers and a commit id only: nothing to mask.
    let setup = async {
        while let Some(report) = setup_rx.recv().await {
            out.push(RunnerFrame::Setup { lease, report });
        }
    };
    // Masked by the watcher (the lease's secrets and the executor's own); the server masks again.
    let memory = async {
        if let Some(rx) = memory_rx.as_mut() {
            while let Some(sync) = rx.recv().await {
                out.push(RunnerFrame::Memory { lease, sync });
            }
        }
    };
    let (outcome, (), (), (), (), ()) = tokio::join!(
        exec.execute(job, started_tx),
        notify,
        forward,
        turns,
        setup,
        memory
    );
    let max = l.max_output_bytes;
    // The lease's credentials and every secret the executor added (`Finished::masks`).
    let mut secrets = secrets;
    if let ExecOutcome::Finished(f) | ExecOutcome::SetupFailed { finished: f, .. } = &outcome {
        secrets.extend(f.masks.iter().cloned());
    }
    let stream = |c: &Captured| stream_result(output::finish(c, max, &secrets));
    let result = match outcome {
        ExecOutcome::Finished(f) => JobResult::Exited {
            exit_code: f.exit_code,
            signal: f.signal,
            timed_out: f.timed_out,
            duration_ms: f.duration.as_millis() as u64,
            queued_ms: f.queued.as_millis() as u64,
            stdout: stream(&f.stdout),
            stderr: stream(&f.stderr),
            result: f
                .result
                .as_ref()
                .map(|c| stream_result(output::finish_json(c, max, &secrets))),
            state: f.state.as_ref().map(stream),
            agent: f.agent,
        },
        ExecOutcome::SetupFailed {
            step,
            message,
            finished: f,
        } => JobResult::SetupFailed {
            step,
            exit_code: f.exit_code,
            timed_out: f.timed_out,
            message: output::mask_text(&message, &secrets),
            duration_ms: f.duration.as_millis() as u64,
            queued_ms: f.queued.as_millis() as u64,
            stdout: stream(&f.stdout),
            stderr: stream(&f.stderr),
        },
        ExecOutcome::SpawnFailed(message) => JobResult::SpawnFailed {
            message: output::mask_text(&message, &secrets),
        },
        ExecOutcome::Expired | ExecOutcome::Interrupted { .. } => JobResult::SpawnFailed {
            message: "the runner had no free slot".into(),
        },
    };
    out.push(RunnerFrame::Finish { lease, result });
}
