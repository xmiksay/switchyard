//! The runners half of the server's 5 s sweep (roadmap Fáze 6, R6/T10): leases no heartbeat renewed
//! in time end `interrupted` (`runner_lost`) and their waiters learn it; a connected runner that
//! may no longer be trusted — revoked, deleted, expired, a personal one whose owner no longer
//! passes the gate or while personal runners are off — is disconnected and its leases end
//! `interrupted` (`runner_revoked`). Tests call [`sweep`] inline.

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::runner::protocol::ErrorCode;
use crate::server::state::AppState;

/// Ends runner `id`'s trust now: its open leases `interrupted`, its connection closed, every
/// late frame refused.
pub async fn end_runner(state: &AppState, id: Uuid) {
    if let Err(e) = state.stores().run().interrupt_leases_of(id).await {
        tracing::error!(error = %e, runner_id = %id, "interrupting a runner's leases failed");
        crate::observe::sweep_error(crate::observe::Sweep::Runners);
    }
    state.hub.kick(id, ErrorCode::Revoked, "runner_revoked");
}

pub async fn sweep(state: &AppState, now: DateTime<Utc>) {
    match state.stores().run().expire_leases(now).await {
        Ok(leases) => {
            for lease in leases {
                tracing::warn!(%lease, "a runner's lease expired without a heartbeat");
                state.hub.lost(lease, "runner_lost");
            }
        }
        Err(e) => {
            tracing::error!(error = %e, "runner sweep: expiring leases failed");
            crate::observe::sweep_error(crate::observe::Sweep::Runners);
        }
    }
    for id in state.hub.connected().into_keys() {
        let keep = match state.stores().runner().get(id).await {
            Ok(Some(runner)) => super::trusted(state, &runner).await,
            Ok(None) => false,
            Err(e) => {
                tracing::error!(error = %e, "runner sweep: loading a runner failed");
                crate::observe::sweep_error(crate::observe::Sweep::Runners);
                true
            }
        };
        if !keep {
            tracing::warn!(runner_id = %id, "a runner no longer trusted is disconnected");
            end_runner(state, id).await;
        }
    }
}
