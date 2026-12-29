//! A lease's `setup` reports recorded on the run's inputs (issue #51), off the lease's message
//! loop so a slow write never holds back its output, turns or input. A lease that ends early —
//! cancelled or timed out (its future dropped) or its runner lost — after the job started marks
//! the step that was running then `interrupted`, so it does not read as "not run" (#59).

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use tokio::sync::mpsc::UnboundedSender;
use tokio::task::JoinHandle;

use crate::runner::protocol::SetupReport;
use crate::store::RunStore;

/// How long the run's outcome waits for the setup reports already sent to be written.
const FLUSH_LIMIT: Duration = Duration::from_secs(5);

/// Which reports are written: one per step the lease listed, the first one only. The channel
/// is unbounded, so this is what bounds it — a runner cannot queue more than `steps` writes.
struct Admit {
    steps: usize,
    seen: BTreeSet<u32>,
}

impl Admit {
    fn admit(&mut self, step: u32) -> bool {
        (step as usize) < self.steps && self.seen.insert(step)
    }

    /// The first step not reported yet — the runner runs them in order, so the one running.
    fn next(&self) -> Option<u32> {
        (0..self.steps as u32).find(|s| !self.seen.contains(s))
    }
}

/// What the writer task records.
enum Record {
    Report(SetupReport),
    Interrupted { step: u32, duration_ms: u64 },
}

/// Writes the reports in arrival order; none at all (no task) for a lease without setup.
pub(super) struct SetupWriter {
    admit: Admit,
    writer: Option<(UnboundedSender<Record>, JoinHandle<()>)>,
    /// Since when the step now running runs: the job's start, then each report's arrival.
    /// `None` until the runner said `started`.
    running_since: Option<Instant>,
    /// A step failed: the runner ends the job, no later step runs.
    failed: bool,
}

impl SetupWriter {
    pub(super) fn spawn(runs: RunStore, run_id: uuid::Uuid, steps: usize) -> Self {
        let writer = (steps > 0).then(|| {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Record>();
            let task = tokio::spawn(async move {
                while let Some(record) = rx.recv().await {
                    let written = match record {
                        Record::Report(report) => runs.record_setup_step(run_id, report).await,
                        Record::Interrupted { step, duration_ms } => {
                            runs.record_setup_interrupted(run_id, step, duration_ms)
                                .await
                        }
                    };
                    if let Err(e) = written {
                        tracing::error!(error = %e, %run_id, "recording a setup step failed");
                    }
                }
            });
            (tx, task)
        });
        Self {
            admit: Admit {
                steps,
                seen: BTreeSet::new(),
            },
            writer,
            running_since: None,
            failed: false,
        }
    }

    /// The runner started the job: its first step runs from now.
    pub(super) fn started(&mut self) {
        self.running_since = Some(Instant::now());
    }

    /// Queues `report` unless its step is not the lease's or was already reported.
    pub(super) fn send(&mut self, report: SetupReport) {
        if !self.admit.admit(report.step) {
            tracing::warn!(
                step = report.step,
                "a setup report for no step or a step again"
            );
            return;
        }
        self.failed |= report.timed_out || report.exit_code != Some(0);
        self.running_since = Some(Instant::now());
        if let Some((tx, _)) = &self.writer {
            let _ = tx.send(Record::Report(report));
        }
    }

    /// The lease ended without the runner's `finish`: the step running then, if any, is
    /// recorded `interrupted` — none before `started`, after a failed step or once every step
    /// reported (the main process was running).
    pub(super) fn interrupted(&mut self) {
        let Some(since) = self.running_since.filter(|_| !self.failed) else {
            return;
        };
        let Some(step) = self.admit.next() else {
            return;
        };
        self.admit.admit(step);
        // One mark per lease: a second call finds nothing running.
        self.running_since = None;
        if let Some((tx, _)) = &self.writer {
            let _ = tx.send(Record::Interrupted {
                step,
                duration_ms: since.elapsed().as_millis() as u64,
            });
        }
    }

    /// Waits — at most [`FLUSH_LIMIT`] — for the reports already sent to be written, so they
    /// are on the run before its outcome; a stalled write is logged and left to finish alone.
    pub(super) async fn flush(mut self) {
        if let Some((tx, task)) = self.writer.take() {
            drop(tx);
            if !joined_within(task, FLUSH_LIMIT).await {
                tracing::warn!("setup reports not written in time; the run's outcome goes first");
            }
        }
    }
}

/// A lease future dropped mid-job (a cancel, the watchdog, a parent stopping it) never reaches
/// [`SetupWriter::flush`]: the step it left running is marked here. The task outlives the
/// channel's sender and writes what was queued.
impl Drop for SetupWriter {
    fn drop(&mut self) {
        if self.writer.is_some() {
            self.interrupted();
        }
    }
}

/// Whether `task` ended within `limit` (it keeps running past it, detached).
async fn joined_within(task: JoinHandle<()>, limit: Duration) -> bool {
    tokio::time::timeout(limit, task).await.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_first_report_of_a_listed_step_is_admitted() {
        let mut a = Admit {
            steps: 2,
            seen: BTreeSet::new(),
        };
        assert!(a.admit(1));
        assert!(!a.admit(1), "a step again");
        assert!(a.admit(0));
        assert!(!a.admit(2), "no such step");
        assert!(!a.admit(u32::MAX));
        let mut none = Admit {
            steps: 0,
            seen: BTreeSet::new(),
        };
        assert!(!none.admit(0));
    }

    #[tokio::test]
    async fn a_stalled_write_does_not_hold_the_outcome() {
        let stuck = tokio::spawn(std::future::pending::<()>());
        assert!(!joined_within(stuck, Duration::from_millis(20)).await);
        let done = tokio::spawn(async {});
        assert!(joined_within(done, Duration::from_secs(5)).await);
    }
}
