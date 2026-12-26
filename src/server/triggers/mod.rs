//! Triggers in the server (roadmap Fáze 3): the hook intake (`POST /hooks/{slug}`), the
//! dispatcher over the delivery queue, the scheduler over `schedules`, and [`fire`] — the one
//! way either starts a run. Concrete in-process tasks for one replica, no trait (R3/T11); the
//! queue and the due times live in Postgres, so a restart loses nothing.

pub mod dispatcher;
pub mod fire;
pub mod intake;
pub mod scheduler;

use tokio::sync::Notify;

/// Wake-ups for the two loops: a delivery accepted, a schedule saved.
#[derive(Default)]
pub struct TriggerSignals {
    pub deliveries: Notify,
    pub schedules: Notify,
}

/// At start, after the leftover runs were interrupted: deliveries left running go back to the
/// queue (or fail, R3/T7), firings left without a run are refused (R3/T6).
pub async fn recover(stores: &crate::store::Stores) {
    match stores.delivery().recover().await {
        Ok(0) => {}
        Ok(n) => tracing::warn!(deliveries = n, "hook deliveries interrupted by a restart"),
        Err(e) => tracing::error!(error = %e, "recovering hook deliveries failed"),
    }
    match stores.schedule().refuse_orphans().await {
        Ok(0) => {}
        Ok(n) => tracing::warn!(firings = n, "schedule firings interrupted before their run"),
        Err(e) => tracing::error!(error = %e, "recovering schedule firings failed"),
    }
}
