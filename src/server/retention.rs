//! Background data-retention sweep: deletes `runs`, finished hook deliveries, schedule
//! firings, the audit of human state changes (`state_changes`), acknowledged agent memory changes (then live memory tombstones no unread change names) older than `Config::retention_days` (`SY_RETENTION_DAYS`; a run's `run_calls` cascade
//! automatically, see `RunStore::purge_expired`'s own doc) and OAuth token families none of whose
//! tokens was usable for that long (`OauthStore::purge_dead_families`), and purges
//! expired `sessions` and their grants via `SessionStore::purge_expired`, orphaned `session`
//! grants via `SessionStore::purge_orphaned_grants`, and expired script state entries via
//! `StateStore::purge_expired` (reads already ignore them; this only reclaims the rows). Started by `cli::serve::run` and
//! stopped with the server rather than left detached — see [`spawn`].

use std::sync::Arc;
use std::time::Duration;

use sea_orm::DatabaseConnection;
use tokio::task::JoinHandle;

use crate::config::Config;
use crate::store::{OauthStore, RunStore, SessionStore, StateStore};

/// How often the sweep runs after its first pass. Retention is configured in whole days, so
/// anything finer than an hour buys no real precision — it would just be idle-DB round trips.
const SWEEP_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// Rows deleted per `DELETE` in [`RunStore::purge_expired`]'s own loop. Small enough that one
/// batch never holds a transaction open long enough to contend with live traffic; large enough
/// that a long-neglected instance with a huge backlog still converges in a sane number of round
/// trips rather than one row at a time.
const RUN_PURGE_BATCH_SIZE: u64 = 5_000;

/// OAuth token families deleted per `DELETE` in [`OauthStore::purge_dead_families`]'s loop. A
/// family holds one row per rotation — up to ~720 for a client refreshing its hourly access token
/// for the whole 30-day lifetime, a few for most — so a batch stays within a few
/// [`RUN_PURGE_BATCH_SIZE`]s of rows even in the worst case.
const OAUTH_PURGE_BATCH_FAMILIES: u64 = 20;

/// Spawns the sweep loop on the current Tokio runtime and returns its handle so the caller can
/// `.abort()` it during shutdown. `tokio::time::interval`'s first tick fires immediately, so the
/// first sweep runs shortly after startup rather than waiting a full [`SWEEP_INTERVAL`].
pub fn spawn(db: DatabaseConnection, cfg: Arc<Config>) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(SWEEP_INTERVAL);
        loop {
            interval.tick().await;
            sweep(&db, cfg.retention_days).await;
        }
    })
}

/// One sweep pass. Exposed separately from [`spawn`] so tests can call it directly against a
/// scratch database instead of starting a server and waiting on a real timer.
///
/// A failure here must never end the task — this is background hygiene, not a request path, so
/// the right response to a transient database error is "log it and try again next tick", not
/// silently stopping retention for the rest of the process's life. Only a non-zero deletion is
/// logged: a "deleted 0" every hour is noise, and the count is the only evidence anyone gets
/// that this is working at all.
pub async fn sweep(db: &DatabaseConnection, retention_days: u32) {
    sweep_triggers(db, retention_days).await;
    sweep_state_changes(db, retention_days).await;
    sweep_memory_changes(db, retention_days).await;
    sweep_oauth_tokens(db, retention_days).await;
    match RunStore::new(db.clone())
        .purge_expired(retention_days, RUN_PURGE_BATCH_SIZE)
        .await
    {
        Ok(0) => {}
        Ok(deleted) => tracing::info!(deleted, "retention: purged expired runs"),
        Err(e) => {
            tracing::error!(error = %e, "retention: failed to purge expired runs");
            crate::observe::sweep_error(crate::observe::Sweep::Retention);
        }
    }

    match crate::store::AgentSessionStore::new(db.clone())
        .purge(retention_days)
        .await
    {
        Ok(0) => {}
        Ok(deleted) => tracing::info!(deleted, "retention: purged ended agent sessions"),
        Err(e) => {
            tracing::error!(error = %e, "retention: failed to purge agent sessions");
            crate::observe::sweep_error(crate::observe::Sweep::Retention);
        }
    }

    match SessionStore::new(db.clone()).purge_expired().await {
        Ok(0) => {}
        Ok(deleted) => tracing::info!(deleted, "retention: purged expired sessions"),
        Err(e) => {
            tracing::error!(error = %e, "retention: failed to purge expired sessions");
            crate::observe::sweep_error(crate::observe::Sweep::Retention);
        }
    }

    match SessionStore::new(db.clone()).purge_orphaned_grants().await {
        Ok(0) => {}
        Ok(deleted) => tracing::info!(deleted, "retention: purged orphaned session grants"),
        Err(e) => {
            tracing::error!(error = %e, "retention: failed to purge orphaned grants");
            crate::observe::sweep_error(crate::observe::Sweep::Retention);
        }
    }

    // R2b/O5: an MCP grant lives as long as its OAuth token family (30 days absolute) and goes an
    // hour after its last token. The run's live check refuses a deleted grant, so tokens a
    // server still caches for it are never used again.
    match SessionStore::new(db.clone()).purge_idle_mcp().await {
        Ok(ids) if ids.is_empty() => {}
        Ok(ids) => tracing::info!(deleted = ids.len(), "retention: purged idle MCP grants"),
        Err(e) => {
            tracing::error!(error = %e, "retention: failed to purge idle MCP grants");
            crate::observe::sweep_error(crate::observe::Sweep::Retention);
        }
    }

    match StateStore::new(db.clone()).purge_expired().await {
        Ok(0) => {}
        Ok(deleted) => tracing::info!(deleted, "retention: purged expired state entries"),
        Err(e) => {
            tracing::error!(error = %e, "retention: failed to purge expired state entries");
            crate::observe::sweep_error(crate::observe::Sweep::Retention);
        }
    }
}

/// Deletes finished hook deliveries and schedule firings older than `days` (`0`: keep). A
/// delivery's id dedupe ends with it, its body fingerprint does not (`hook_seen_bodies`, kept by
/// `DeliveryStore::purge`); an `hmac` preset with a timestamp refuses an old replay by its window.
async fn sweep_triggers(db: &DatabaseConnection, days: u32) {
    if days == 0 {
        return;
    }
    let before = chrono::Utc::now() - chrono::Duration::days(days.into());
    match crate::store::DeliveryStore::new(db.clone())
        .purge(before)
        .await
    {
        Ok(0) => {}
        Ok(deleted) => tracing::info!(deleted, "retention: purged hook deliveries"),
        Err(e) => {
            tracing::error!(error = %e, "retention: failed to purge hook deliveries");
            crate::observe::sweep_error(crate::observe::Sweep::Retention);
        }
    }
    match crate::store::ScheduleStore::new(db.clone())
        .purge_firings(before)
        .await
    {
        Ok(0) => {}
        Ok(deleted) => tracing::info!(deleted, "retention: purged schedule firings"),
        Err(e) => {
            tracing::error!(error = %e, "retention: failed to purge schedule firings");
            crate::observe::sweep_error(crate::observe::Sweep::Retention);
        }
    }
}

/// Deletes the audit rows of human state changes (`state_changes`, issue #81) older than `days`
/// (`0`: keep).
async fn sweep_state_changes(db: &DatabaseConnection, days: u32) {
    if days == 0 {
        return;
    }
    let before = chrono::Utc::now() - chrono::Duration::days(days.into());
    match StateStore::new(db.clone()).purge_changes(before).await {
        Ok(0) => {}
        Ok(deleted) => tracing::info!(deleted, "retention: purged state change audit rows"),
        Err(e) => {
            tracing::error!(error = %e, "retention: failed to purge state change audit rows");
            crate::observe::sweep_error(crate::observe::Sweep::Retention);
        }
    }
}

/// Deletes the acknowledged agent memory changes (issue #65) older than `days` (`0`: keep);
/// unread ones stay until someone acknowledges them.
async fn sweep_memory_changes(db: &DatabaseConnection, days: u32) {
    if days == 0 {
        return;
    }
    let before = chrono::Utc::now() - chrono::Duration::days(days.into());
    let store = crate::store::MemoryStore::new(db.clone());
    match store.purge_changes(before).await {
        Ok(0) => {}
        Ok(deleted) => tracing::info!(deleted, "retention: purged acknowledged memory changes"),
        Err(e) => {
            tracing::error!(error = %e, "retention: failed to purge memory changes");
            crate::observe::sweep_error(crate::observe::Sweep::Retention);
        }
    }
    // After the changes: a tombstone goes once no unread change names its file.
    match store.purge_tombstones(before).await {
        Ok(0) => {}
        Ok(deleted) => tracing::info!(deleted, "retention: purged deleted memory files"),
        Err(e) => {
            tracing::error!(error = %e, "retention: failed to purge deleted memory files");
            crate::observe::sweep_error(crate::observe::Sweep::Retention);
        }
    }
}

/// Deletes OAuth token families (`oauth_tokens`) whose every token stopped being usable more than
/// `days` ago (`0`: keep) — whole families, so neither reuse detection nor the absolute lifetime of
/// a family still in use loses a row; the expiry report (#66) has dropped them by then too.
async fn sweep_oauth_tokens(db: &DatabaseConnection, days: u32) {
    if days == 0 {
        return;
    }
    let before = chrono::Utc::now() - chrono::Duration::days(days.into());
    match OauthStore::new(db.clone())
        .purge_dead_families(before, OAUTH_PURGE_BATCH_FAMILIES)
        .await
    {
        Ok(0) => {}
        Ok(deleted) => tracing::info!(deleted, "retention: purged dead OAuth token families"),
        Err(e) => {
            tracing::error!(error = %e, "retention: failed to purge OAuth token families");
            crate::observe::sweep_error(crate::observe::Sweep::Retention);
        }
    }
}
