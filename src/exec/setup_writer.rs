//! A lease's `setup` reports recorded on the run's inputs (issue #51), off the lease's message
//! loop so a slow write never holds back its output, turns or input.

use std::collections::BTreeSet;
use std::time::Duration;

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
}

/// Writes the reports in arrival order; none at all (no task) for a lease without setup.
pub(super) struct SetupWriter {
    admit: Admit,
    writer: Option<(UnboundedSender<SetupReport>, JoinHandle<()>)>,
}

impl SetupWriter {
    pub(super) fn spawn(runs: RunStore, run_id: uuid::Uuid, steps: usize) -> Self {
        let writer = (steps > 0).then(|| {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<SetupReport>();
            let task = tokio::spawn(async move {
                while let Some(report) = rx.recv().await {
                    if let Err(e) = runs.record_setup_step(run_id, report).await {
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
        }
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
        if let Some((tx, _)) = &self.writer {
            let _ = tx.send(report);
        }
    }

    /// Waits — at most [`FLUSH_LIMIT`] — for the reports already sent to be written, so they
    /// are on the run before its outcome; a stalled write is logged and left to finish alone.
    pub(super) async fn flush(self) {
        if let Some((tx, task)) = self.writer {
            drop(tx);
            if !joined_within(task, FLUSH_LIMIT).await {
                tracing::warn!("setup reports not written in time; the run's outcome goes first");
            }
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
