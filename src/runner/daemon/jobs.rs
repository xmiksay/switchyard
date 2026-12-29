//! One lease on the daemon (roadmap Fáze 6): the job runs through the local executor (the
//! `__exec` shim, its own process group and working directory, TERM → grace → KILL); `started`,
//! each setup step's end (`setup`, protocol v4), every output line (masked against the lease's `mask` variables, then cut) and `finish` (masked and cut,
//! `command::output::finish`) go back to the server. A `cancel` aborts the task: the dropped
//! future kills the process group.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;
use uuid::Uuid;

use crate::command::{Captured, output};
use crate::exec::{ExecOutcome, Job, JobExecutor, LocalExecutor, Placement, SessionIo};
use crate::model::Scope;
use crate::runner::protocol::{
    AgentReport, JobMain, JobResult, RunnerFrame, SetupReport, SetupStep, StreamResult, TurnReport,
};

use super::queue::Queue;

/// A lease this daemon runs: its task, and a session's stdin messages (Fáze 8).
pub struct RunningJob {
    task: AbortHandle,
    input: Option<mpsc::Sender<String>>,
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
    let task = tokio::spawn(async move {
        run(&exec, &out, lease, session).await;
        if let Ok(mut r) = done.lock() {
            r.remove(&id);
        }
    });
    r.insert(
        id,
        RunningJob {
            task: task.abort_handle(),
            input: input_tx,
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

async fn run(exec: &LocalExecutor, out: &Queue, l: Lease, input: Option<mpsc::Receiver<String>>) {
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
    let turns = async {
        while let Some(report) = turns_rx.recv().await {
            out.push(RunnerFrame::Turn {
                lease,
                report: mask_turn(report, &secrets),
            });
        }
    };
    // Numbers and a commit id only: nothing to mask.
    let setup = async {
        while let Some(report) = setup_rx.recv().await {
            out.push(RunnerFrame::Setup { lease, report });
        }
    };
    let (outcome, (), (), (), ()) =
        tokio::join!(exec.execute(job, started_tx), notify, forward, turns, setup);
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
            agent: f.agent.map(|a| mask_report(a, &secrets)),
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

/// The lease's credentials out of a turn's text.
fn mask_turn(mut r: TurnReport, secrets: &[String]) -> TurnReport {
    r.text = r.text.map(|t| output::mask_text(&t, secrets));
    r
}

/// The lease's credentials out of the report's free text (the runtime already saw masked lines;
/// this covers what it built from them) and its `structured_output` once more — withheld when a
/// secret touches a number or literal in it.
fn mask_report(mut r: AgentReport, secrets: &[String]) -> AgentReport {
    r.text = r.text.map(|t| output::mask_text(&t, secrets));
    r.structured_output = r
        .structured_output
        .and_then(|v| output::masked_value(&v, secrets));
    r
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_reports_structured_output_holding_a_secret_in_a_number_is_withheld() {
        let report = |so: serde_json::Value| AgentReport {
            structured_output: Some(so),
            ..AgentReport::default()
        };
        for (so, secret) in [
            (json!({"x": 912345678}), "12345678"),
            // As the runner's parse leaves it: an `f64` of seventeen digits.
            (
                serde_json::from_str(r#"{"n": 12345678901234567890123}"#).unwrap(),
                "12345678901234567890123",
            ),
            (json!({"x": 1.5}), "1.50"),
        ] {
            let r = mask_report(report(so.clone()), &[secret.to_owned()]);
            assert_eq!(r.structured_output, None, "{so}");
        }
        let r = mask_report(
            report(json!({"t": "a LONG-SECRET-1", "n": 7})),
            &["LONG-SECRET-1".into()],
        );
        assert_eq!(r.structured_output, Some(json!({"t": "a ***", "n": 7})));
    }
}
