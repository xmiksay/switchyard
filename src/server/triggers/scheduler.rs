//! The in-process scheduler (roadmap Fáze 3, T6): one task over `schedules.next_run_at` in
//! Postgres. A [`tick`] at `now`, in one transaction, takes every due schedule and for its due
//! time records exactly one firing:
//!
//! - **`missed`** — due more than a minute ago (the server was down, not merely late): no run,
//!   and the next due time is after `now` — no catch-up, at most one `missed` per outage;
//! - **`skipped`** — the run of its last `started` / `manual` firing still runs (overlap);
//! - **`started`** — otherwise; the run starts after the commit.
//!
//! The due time moves on in the same transaction, and `UNIQUE (schedule_id, scheduled_for)`
//! backs it up: a firing is never doubled, by a second tick or a restart. A crash between the
//! commit and the start leaves a `started` firing without a run, which the next start marks
//! `refused` — at most once, deliberately.

use std::time::Duration;

use chrono::{DateTime, Utc};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::model::{ScheduleDef, TriggerKind};
use crate::runtime::RunHandle;
use crate::server::state::AppState;
use crate::store::{FiringStatus, StoreError};
use crate::trigger::MISSED_GRACE_SECS;
use crate::trigger::cron::{next_after, parse, zone};
use crate::trigger::delivery::schedule_event;

use super::fire::{FireError, Firing, fire};

/// The longest the loop sleeps without looking (a schedule saved meanwhile wakes it sooner).
const MAX_SLEEP: Duration = Duration::from_secs(30);

/// What one tick did.
#[derive(Default)]
pub struct TickReport {
    pub started: Vec<RunHandle>,
    pub skipped: usize,
    pub missed: usize,
    pub refused: usize,
}

/// The due time after `after` of `schedule`, or `None` when its expression does not evaluate.
pub fn next_due(schedule: &ScheduleDef, after: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let cron = parse(&schedule.cron).ok()?;
    next_after(&cron, zone(&schedule.timezone).ok()?, after)
}

/// One pass at `now` (explicit, so tests drive time).
pub async fn tick(state: &AppState, now: DateTime<Utc>) -> Result<TickReport, StoreError> {
    let schedules = state.stores().schedule();
    let tick = schedules.tick().await?;
    let mut report = TickReport::default();
    let mut to_start: Vec<(ScheduleDef, Uuid, DateTime<Utc>)> = Vec::new();
    for s in tick.due(now).await? {
        let Some(due) = s.next_run_at else {
            continue;
        };
        let status = if (now - due).num_seconds() > MISSED_GRACE_SECS {
            FiringStatus::Missed
        } else if tick.running(s.id).await? {
            FiringStatus::Skipped
        } else {
            FiringStatus::Started
        };
        let recorded = tick.record(s.id, due, status, None).await?;
        match (status, recorded) {
            (FiringStatus::Started, Some(id)) => to_start.push((s.clone(), id, due)),
            (FiringStatus::Missed, Some(_)) => report.missed += 1,
            (FiringStatus::Skipped, Some(_)) => report.skipped += 1,
            _ => {}
        }
        tick.advance(s.id, next_due(&s, now.max(due))).await?;
    }
    tick.commit().await?;
    for (s, firing, due) in to_start {
        match start(state, &s, firing, due, now).await {
            Some(handle) => report.started.push(handle),
            None => report.refused += 1,
        }
    }
    Ok(report)
}

/// Starts the run of a recorded firing and links it; `None` when the fire was refused.
pub async fn start(
    state: &AppState,
    s: &ScheduleDef,
    firing: Uuid,
    due: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Option<RunHandle> {
    let f = Firing {
        kind: TriggerKind::Schedule,
        trigger_id: s.id,
        slug: &s.slug,
        scope: s.scope,
        target: s.target.as_ref(),
        stored_problems: &s.problems,
        args: s.args.clone(),
        event: schedule_event(&firing.to_string(), due, now),
        event_id: firing,
    };
    let (run, error) = match fire(state, f).await {
        Ok(handle) => (Some(handle), None),
        Err(FireError::Refused(reason)) => (None, Some(reason)),
        Err(FireError::Internal) => (None, Some("internal error".to_owned())),
    };
    let settled = state
        .stores()
        .schedule()
        .settle_firing(firing, run.as_ref().map(RunHandle::id), error.as_deref())
        .await;
    if let Err(e) = settled {
        tracing::error!(error = %e, "scheduler: settling a firing failed");
        crate::observe::sweep_error(crate::observe::Sweep::Schedules);
    }
    run
}

/// Spawns the scheduler loop; the caller aborts it at shutdown.
pub fn spawn(state: AppState) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            if let Err(e) = tick(&state, Utc::now()).await {
                tracing::error!(error = %e, "scheduler: tick failed");
                crate::observe::sweep_error(crate::observe::Sweep::Schedules);
            }
            let wait = match state.stores().schedule().next_due().await {
                Ok(Some(at)) => (at - Utc::now()).to_std().unwrap_or(Duration::ZERO),
                Ok(None) | Err(_) => MAX_SLEEP,
            };
            tokio::select! {
                _ = state.triggers.schedules.notified() => {}
                _ = tokio::time::sleep(wait.clamp(Duration::from_millis(200), MAX_SLEEP)) => {}
            }
        }
    })
}
