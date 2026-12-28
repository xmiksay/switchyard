//! The server's watch over its runs (roadmap 2d, R2d/T10): at start, whatever the previous process
//! left running is `interrupted`; then every few seconds the runs the database says must stop —
//! a cancel requested from another process, a disabled initiator (`switchyard user disable`
//! runs in the CLI, identity §7), a revoked space token — are signalled in the registry. Each run
//! also carries its own watchdog; this is the cross-process half.

use std::sync::Arc;
use std::time::Duration;

use tokio::task::{AbortHandle, JoinHandle};

use crate::runtime::RunRegistry;
use crate::store::RunStore;

use super::state::AppState;

/// How often the database is asked which runs to stop. Enough for a security cancel; cheap.
pub const SWEEP_INTERVAL: Duration = Duration::from_secs(5);

/// Failed lock checks in a row that count as a loss. A definite "not held" is a loss at once; a
/// query that errors once (a network blip) is retried on the next tick, never more.
const LOCK_CHECK_FAILURES: u32 = 2;

/// Marks every run a previous process left `queued`/`running` as `interrupted`, and ends their
/// sessions (they may continue, Fáze 8).
pub async fn interrupt_leftovers(runs: &RunStore) {
    match runs.interrupt_running().await {
        Ok(0) => {}
        Ok(n) => tracing::warn!(
            runs = n,
            "runs left running by the previous process interrupted"
        ),
        Err(e) => {
            tracing::error!(error = %e, "interrupting leftover runs failed");
            crate::observe::sweep_error(crate::observe::Sweep::Runs);
        }
    }
    settle_sessions(runs).await;
}

/// Ends every session whose run ended without settling it (a crash between the two); the
/// sessions settled.
pub async fn settle_sessions(runs: &RunStore) -> Vec<uuid::Uuid> {
    match runs.sessions().settle(None).await {
        Ok(settled) => settled,
        Err(e) => {
            tracing::error!(error = %e, "settling agent sessions failed");
            crate::observe::sweep_error(crate::observe::Sweep::Runs);
            Vec::new()
        }
    }
}

/// One pass: signals every run the database says must stop. Returns how many were signalled.
pub async fn sweep_once(runs: &RunStore, registry: &RunRegistry) -> usize {
    match runs.cancel_candidates().await {
        Ok(ids) => ids.into_iter().filter(|id| registry.cancel(*id)).count(),
        Err(e) => {
            tracing::error!(error = %e, "runs supervisor: listing runs to cancel failed");
            crate::observe::sweep_error(crate::observe::Sweep::Runs);
            0
        }
    }
}

/// Spawns the sweep loop — runs, then runners' leases and trust (Fáze 6); the caller aborts it
/// at shutdown. `acting` are the loops that act for the leader (hook dispatcher, scheduler,
/// retention): losing the lock aborts them here, before `serve` starts draining requests, so a
/// new leader never shares the work with this instance.
pub fn spawn(state: AppState, acting: Vec<AbortHandle>) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(SWEEP_INTERVAL);
        let runs = state.stores().run();
        let registry: Arc<RunRegistry> = state.runs.clone();
        let mut failures = 0;
        loop {
            interval.tick().await;
            if let Some(leader) = &state.leader {
                let lost = match leader.check().await {
                    Ok(held) => {
                        failures = 0;
                        !held
                    }
                    Err(e) => {
                        failures += 1;
                        tracing::error!(error = %e, failures, "checking the leader lock failed");
                        failures >= LOCK_CHECK_FAILURES
                    }
                };
                if lost {
                    // Another instance may take over now; this one must stop acting at once.
                    tracing::error!("the leader lock was lost; shutting down");
                    for task in &acting {
                        task.abort();
                    }
                    state.shutdown.notify_one();
                    return;
                }
            }
            sweep_once(&runs, &registry).await;
            // A session the idle timeout ended with a message caught in it continues (Fáze 8).
            for id in settle_sessions(&runs).await {
                crate::runtime::agent_session_resume::continue_queued(state.executor(), id).await;
            }
            super::runners::supervisor::sweep(&state, chrono::Utc::now()).await;
        }
    })
}
