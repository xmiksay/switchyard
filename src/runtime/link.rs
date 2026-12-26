//! [`RunLink`]: what a running script's host shares with its run — split from `run.rs` to keep
//! it under the line cap.

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use uuid::Uuid;

use crate::store::StoreError;

use super::Executor;
use super::inflight::InFlight;
use super::partial::BatchEntry;
use super::registry::{RunEvent, RunEvents};
use super::run::{RunSpec, Started};

/// What a running script's host shares with the run it belongs to: the audit sink every call
/// lands in (kept even if the body is dropped by a cancel), the live event stream, and what a
/// child run needs.
pub struct RunLink<'a> {
    pub run_id: Uuid,
    pub audit: &'a Mutex<Vec<BatchEntry>>,
    /// Calls sent whose outcome is not in `audit` yet.
    pub in_flight: &'a InFlight,
    pub events: Option<Arc<RunEvents>>,
    /// What a child run (`endpoint()`) starts from.
    pub(crate) run: Option<(&'a Executor, &'a RunSpec, &'a Started)>,
    /// This run already marked its first write.
    pub(crate) wrote: AtomicBool,
}

impl RunLink<'_> {
    /// Before the first dispatch of a `write` api_call (sent or not, its effect is unknown):
    /// stamps `first_write_at` on this run and every ancestor, and waits for it, so the mark
    /// survives a crash right after the send. A hook delivery is never retried past it (R3/T7).
    /// `state_*` writes do not count (Rozhodnutí 3/O4).
    ///
    /// Fails closed: an error means the mark is not stored, and the caller must not dispatch the
    /// write — the dispatcher would otherwise see no `first_write_at` and repeat the side effect.
    pub async fn mark_write(&self) -> Result<(), StoreError> {
        if self.wrote.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let Some((exec, spec, started)) = self.run else {
            return Ok(());
        };
        let mut ids = spec
            .parent
            .as_ref()
            .map(|p| p.ancestors.clone())
            .unwrap_or_default();
        ids.push(started.id);
        exec.stores.run().mark_write(&ids).await.inspect_err(|e| {
            // Not marked: the next write tries again rather than riding on this failure.
            self.wrote.store(false, Ordering::SeqCst);
            tracing::error!(error = %e, run_id = %started.id, "marking the first write failed");
        })
    }

    /// Publishes `entries` (already re-indexed onto the run's `seq`) as `call` events.
    pub fn publish_calls(&self, entries: &[BatchEntry]) {
        let Some(events) = &self.events else {
            return;
        };
        for e in entries {
            events.publish(RunEvent::call(self.run_id, e));
        }
    }
}
