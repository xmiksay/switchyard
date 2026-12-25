//! One lease on the daemon (roadmap Fáze 6): the job runs through the local executor (the
//! `__exec` shim, its own process group and working directory, TERM → grace → KILL); `started`,
//! every output line (masked against the lease's `mask` variables, then cut) and `finish` (masked and cut,
//! `command::output::finish`) go back to the server. A `cancel` aborts the task: the dropped
//! future kills the process group.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;
use uuid::Uuid;

use crate::command::output;
use crate::exec::{CommandExecutor, CommandJob, ExecOutcome, LocalExecutor, Placement};
use crate::model::Scope;
use crate::runner::protocol::{JobResult, RunnerFrame, StreamResult};
use crate::secret::Secret;

/// The leases this daemon runs right now.
pub type Running = Arc<Mutex<BTreeMap<Uuid, AbortHandle>>>;

pub struct Lease {
    pub lease: Uuid,
    pub run_id: Uuid,
    pub command: String,
    pub argv: Vec<String>,
    pub env: BTreeMap<String, String>,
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
pub fn start(
    exec: Arc<LocalExecutor>,
    running: Running,
    out: mpsc::UnboundedSender<RunnerFrame>,
    lease: Lease,
) {
    let id = lease.lease;
    let Ok(mut r) = running.lock() else { return };
    if r.contains_key(&id) {
        return;
    }
    let done = Arc::clone(&running);
    let task = tokio::spawn(async move {
        run(&exec, &out, lease).await;
        if let Ok(mut r) = done.lock() {
            r.remove(&id);
        }
    });
    r.insert(id, task.abort_handle());
}

/// Stops a lease's job; `false` when it does not run here.
pub fn cancel(running: &Running, lease: Uuid) -> bool {
    let handle = running.lock().ok().and_then(|mut r| r.remove(&lease));
    match handle {
        Some(h) => {
            h.abort();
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

async fn run(exec: &LocalExecutor, out: &mpsc::UnboundedSender<RunnerFrame>, l: Lease) {
    let secrets: Vec<Vec<u8>> = l
        .mask
        .iter()
        .filter_map(|v| l.env.get(v))
        .filter(|v| !v.is_empty())
        .map(|v| v.as_bytes().to_vec())
        .collect();
    let (lines_tx, mut lines_rx) = mpsc::channel(1024);
    let job = CommandJob {
        run_id: l.run_id,
        command: l.command,
        argv: l.argv,
        env: l
            .env
            .into_iter()
            .map(|(k, v)| (k, Secret::from_raw(v)))
            .collect(),
        max_duration: l.max_duration,
        // The server hands out no more leases than the capacity: a slot is free at once.
        queue_ttl: Duration::from_secs(60),
        max_output_bytes: l.max_output_bytes,
        mask: l.mask,
        placement: Placement {
            scope: Scope::Space,
            labels: BTreeSet::new(),
        },
        lines: Some(lines_tx),
    };
    let lease = l.lease;
    let (started_tx, started_rx) = oneshot::channel();
    let notify = async {
        if started_rx.await.is_ok() {
            let _ = out.send(RunnerFrame::Started { lease });
        }
    };
    let forward = async {
        let mut seq = 0;
        while let Some(line) = lines_rx.recv().await {
            seq += 1;
            let _ = out.send(RunnerFrame::Event {
                lease,
                seq,
                stream: line.stream,
                line: output::mask_line(&line.line, crate::exec::MAX_LINE_BYTES, &secrets),
            });
        }
    };
    let (outcome, (), ()) = tokio::join!(exec.execute(job, started_tx), notify, forward);
    let max = l.max_output_bytes;
    let result = match outcome {
        ExecOutcome::Finished(f) => JobResult::Exited {
            exit_code: f.exit_code,
            signal: f.signal,
            timed_out: f.timed_out,
            duration_ms: f.duration.as_millis() as u64,
            queued_ms: f.queued.as_millis() as u64,
            stdout: stream_result(output::finish(&f.stdout, max, &secrets)),
            stderr: stream_result(output::finish(&f.stderr, max, &secrets)),
        },
        ExecOutcome::SpawnFailed(message) => JobResult::SpawnFailed { message },
        ExecOutcome::Expired | ExecOutcome::Interrupted { .. } => JobResult::SpawnFailed {
            message: "the runner had no free slot".into(),
        },
    };
    let _ = out.send(RunnerFrame::Finish { lease, result });
}
