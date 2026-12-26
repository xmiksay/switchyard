//! The hook dispatcher (roadmap Fáze 3, T7/T12): takes due deliveries from the database queue —
//! woken by the intake, or every second — starts each one's run, and settles the delivery when
//! the run ends.
//!
//! **Retry only before the first write:** a run that failed, timed out or was interrupted
//! without dispatching a `write` api_call anywhere in its tree (`runs.first_write_at`) is retried
//! after 30 s, 2 min, 10 min, 30 min while attempts remain; once it wrote, the effect is unknown
//! and the delivery fails (a person redelivers). A cancelled run fails without retry; a denied
//! one, or a refused fire, is `refused`.

use std::time::Duration;

use chrono::Utc;
use tokio::task::JoinHandle;

use crate::model::{HookDef, TriggerKind};
use crate::runtime::RunResult;
use crate::server::state::AppState;
use crate::store::{DeliveryRecord, DeliveryStatus, RunOutcome, RunState, RunVisibility};
use crate::trigger::RETRY_BACKOFF_SECS;
use crate::trigger::delivery::hook_event;

use super::fire::{FireError, Firing, fire};

/// How often the queue is looked at without a wake-up (a retry falling due).
const POLL: Duration = Duration::from_secs(1);

/// Spawns the dispatcher loop; the caller aborts it at shutdown.
pub fn spawn(state: AppState) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = state.triggers.deliveries.notified() => {}
                _ = tokio::time::sleep(POLL) => {}
            }
            loop {
                match state.stores().delivery().claim_next(Utc::now()).await {
                    Ok(Some(d)) => {
                        tokio::spawn(process(state.clone(), d));
                    }
                    Ok(None) => break,
                    Err(e) => {
                        tracing::error!(error = %e, "dispatcher: claiming a delivery failed");
                        crate::observe::sweep_error(crate::observe::Sweep::Hooks);
                        break;
                    }
                }
            }
        }
    })
}

/// Claims and processes every due delivery inline, one after another — the loop's work without
/// the loop (tests). Returns how many it processed.
pub async fn drain(state: &AppState) -> usize {
    let mut n = 0;
    while let Ok(Some(d)) = state.stores().delivery().claim_next(Utc::now()).await {
        process(state.clone(), d).await;
        n += 1;
    }
    n
}

/// Runs one claimed delivery to its end and settles it.
pub async fn process(state: AppState, d: DeliveryRecord) {
    let stores = state.stores();
    let hook = match stores.hook().by_id(d.hook_id).await {
        Ok(Some(h)) => h,
        Ok(None) => return,
        Err(e) => {
            tracing::error!(error = %e, "dispatcher: loading the hook failed");
            crate::observe::sweep_error(crate::observe::Sweep::Hooks);
            return settle(&state, &d, Settle::Failed("internal error".into())).await;
        }
    };
    let event = hook_event(
        &d.delivery_id,
        d.event_type.as_deref(),
        d.received_at,
        &d.headers,
        &d.body,
    );
    let firing = Firing {
        kind: TriggerKind::Hook,
        trigger_id: hook.id,
        slug: &hook.slug,
        scope: hook.scope,
        target: hook.target.as_ref(),
        stored_problems: &hook.problems,
        args: serde_json::json!({}),
        event,
        event_id: d.id,
    };
    let outcome = match fire(&state, firing).await {
        Err(FireError::Refused(reason)) => Settle::Refused(reason),
        Err(FireError::Internal) => decide(&state, &hook, &d, None, "internal error").await,
        Ok(mut handle) => {
            if let Err(e) = stores.delivery().set_run(d.id, handle.id()).await {
                tracing::error!(error = %e, "dispatcher: linking the run failed");
                crate::observe::sweep_error(crate::observe::Sweep::Hooks);
            }
            match handle.wait(None).await {
                Some(result) => from_result(&state, &hook, &d, &result).await,
                None => Settle::Failed("the run ended without a result".into()),
            }
        }
    };
    settle(&state, &d, outcome).await;
}

enum Settle {
    Succeeded,
    Refused(String),
    Failed(String),
    Retry(chrono::DateTime<Utc>, String),
}

async fn from_result(
    state: &AppState,
    hook: &HookDef,
    d: &DeliveryRecord,
    r: &RunResult,
) -> Settle {
    let error = r
        .error
        .clone()
        .unwrap_or_else(|| "the run failed".to_owned());
    match (r.status, r.outcome) {
        (RunState::Succeeded, _) => Settle::Succeeded,
        (_, Some(RunOutcome::Denied)) => Settle::Refused(error),
        (RunState::Cancelled, _) => Settle::Failed("the run was cancelled".into()),
        _ => decide(state, hook, d, Some(r.run_id), &error).await,
    }
}

/// Retry, or fail: the T7 rule.
async fn decide(
    state: &AppState,
    hook: &HookDef,
    d: &DeliveryRecord,
    run_id: Option<uuid::Uuid>,
    error: &str,
) -> Settle {
    let wrote = match run_id {
        None => false,
        Some(id) => match state.stores().run().get(&RunVisibility::All, id).await {
            Ok(Some((detail, _))) => detail.first_write_at.is_some(),
            // Unknown is treated as written: never risk repeating a side effect.
            _ => true,
        },
    };
    if wrote {
        return Settle::Failed(format!("{error} (after a write: not retried)"));
    }
    if d.attempts >= hook.limits.max_attempts {
        return Settle::Failed(format!("{error} (attempts exhausted)"));
    }
    Settle::Retry(Utc::now() + backoff(d.attempts), error.to_owned())
}

/// The wait after attempt `attempts` (1-based).
pub fn backoff(attempts: u32) -> chrono::Duration {
    let i = usize::try_from(attempts.saturating_sub(1)).unwrap_or(usize::MAX);
    let secs = RETRY_BACKOFF_SECS
        .get(i)
        .or(RETRY_BACKOFF_SECS.last())
        .copied()
        .unwrap_or(1800);
    chrono::Duration::seconds(secs)
}

async fn settle(state: &AppState, d: &DeliveryRecord, outcome: Settle) {
    let deliveries = state.stores().delivery();
    let done = match &outcome {
        Settle::Succeeded => {
            deliveries
                .finish(d.id, DeliveryStatus::Succeeded, None)
                .await
        }
        Settle::Refused(e) => {
            deliveries
                .finish(d.id, DeliveryStatus::Refused, Some(e))
                .await
        }
        Settle::Failed(e) => {
            deliveries
                .finish(d.id, DeliveryStatus::Failed, Some(e))
                .await
        }
        Settle::Retry(at, e) => deliveries.retry_at(d.id, *at, Some(e)).await,
    };
    if let Err(e) = done {
        tracing::error!(error = %e, delivery = %d.id, "dispatcher: settling a delivery failed");
        crate::observe::sweep_error(crate::observe::Sweep::Hooks);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_grows_and_stays_at_its_last_step() {
        assert_eq!(backoff(1).num_seconds(), 30);
        assert_eq!(backoff(2).num_seconds(), 120);
        assert_eq!(backoff(4).num_seconds(), 1800);
        assert_eq!(backoff(9).num_seconds(), 1800);
    }
}
