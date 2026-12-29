//! A hook's deliveries (roadmap Fáze 3): `GET /api/hooks/{slug}/deliveries[/{id}]` for whoever
//! reviews the hook (`admin`, `hook.<slug>.review`, the owner), `POST …/{id}/redeliver` for whoever
//! manages it — a new production attempt with the hook's own identity — and `POST
//! /api/hooks/{slug}/replay`, a test run of its script with a delivery as `event()`
//! ([`super::replay`]).

use std::collections::BTreeMap;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::model::TriggerKind;
use crate::server::state::AppState;
use crate::store::{DeliveryRecord, RunOutcome, RunState};

use super::hooks::{managed, readable};
use super::triggers;
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/hooks/{slug}/deliveries", get(list))
        .route("/hooks/{slug}/deliveries/{id}", get(get_one))
        .route("/hooks/{slug}/deliveries/{id}/redeliver", post(redeliver))
        .route("/hooks/{slug}/replay", post(super::replay::replay))
}

#[derive(Debug, Serialize)]
pub struct DeliveryView {
    id: Uuid,
    delivery_id: String,
    event_type: Option<String>,
    received_at: String,
    status: String,
    attempts: u32,
    next_attempt_at: Option<String>,
    run_id: Option<Uuid>,
    /// The started run's lifecycle state; `None` without a run (or once it was purged).
    run_status: Option<RunState>,
    /// The started run's outcome; `None` until it finished, or without a run.
    run_outcome: Option<RunOutcome>,
    error: Option<String>,
    finished_at: Option<String>,
    /// Only on the single-delivery route.
    #[serde(skip_serializing_if = "Option::is_none")]
    headers: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<Value>,
}

type RunStates = BTreeMap<Uuid, (RunState, Option<RunOutcome>)>;

fn view(d: &DeliveryRecord, runs: &RunStates, full: bool) -> DeliveryView {
    let run = d.run_id.and_then(|id| runs.get(&id).copied());
    DeliveryView {
        id: d.id,
        delivery_id: d.delivery_id.clone(),
        event_type: d.event_type.clone(),
        received_at: d.received_at.to_rfc3339(),
        status: d.status.clone(),
        attempts: d.attempts,
        next_attempt_at: d.next_attempt_at.map(|t| t.to_rfc3339()),
        run_id: d.run_id,
        run_status: run.map(|r| r.0),
        run_outcome: run.and_then(|r| r.1),
        error: d.error.clone(),
        finished_at: d.finished_at.map(|t| t.to_rfc3339()),
        headers: full.then(|| d.headers.clone()),
        body: full.then(|| d.body.clone()),
    }
}

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    limit: Option<u64>,
}

/// The delivery `id` of hook `slug`, if `caller` reviews the hook.
pub(crate) async fn reviewed(
    state: &AppState,
    caller: &Caller,
    slug: &str,
    id: Uuid,
) -> Result<DeliveryRecord, ApiError> {
    let hook = readable(state, caller, slug).await?;
    triggers::review(caller, TriggerKind::Hook, &hook.slug)?;
    state
        .stores()
        .delivery()
        .get(hook.id, id)
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(|| ApiError::NotFound(format!("delivery {id} not found")))
}

async fn list(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<DeliveryView>>, ApiError> {
    let hook = readable(&state, &caller, &slug).await?;
    triggers::review(&caller, TriggerKind::Hook, &hook.slug)?;
    let rows = state
        .stores()
        .delivery()
        .list(hook.id, q.limit.unwrap_or(50).min(500))
        .await
        .map_err(ApiError::from_store)?;
    let runs = triggers::run_states(&state, rows.iter().filter_map(|d| d.run_id)).await?;
    Ok(Json(rows.iter().map(|d| view(d, &runs, false)).collect()))
}

async fn get_one(
    State(state): State<AppState>,
    caller: Caller,
    Path((slug, id)): Path<(String, Uuid)>,
) -> Result<Json<DeliveryView>, ApiError> {
    let d = reviewed(&state, &caller, &slug, id).await?;
    let runs = triggers::run_states(&state, d.run_id.into_iter()).await?;
    Ok(Json(view(&d, &runs, true)))
}

async fn redeliver(
    State(state): State<AppState>,
    caller: Caller,
    Path((slug, id)): Path<(String, Uuid)>,
) -> Result<StatusCode, ApiError> {
    let hook = managed(&state, &caller, &slug).await?;
    let queued = state
        .stores()
        .delivery()
        .redeliver(hook.id, id)
        .await
        .map_err(ApiError::from_store)?;
    if !queued {
        return Err(ApiError::Conflict(
            "the delivery is not finished, or does not exist".into(),
        ));
    }
    state.triggers.deliveries.notify_one();
    Ok(StatusCode::ACCEPTED)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use serde_json::json;

    fn record(run_id: Option<Uuid>) -> DeliveryRecord {
        DeliveryRecord {
            id: Uuid::new_v4(),
            hook_id: Uuid::new_v4(),
            delivery_id: "d-1".into(),
            event_type: None,
            received_at: Utc::now(),
            headers: json!({}),
            body: json!({}),
            status: "succeeded".into(),
            attempts: 1,
            next_attempt_at: None,
            run_id,
            error: None,
            finished_at: None,
        }
    }

    #[test]
    fn a_row_shows_its_runs_state_and_outcome_or_nothing() {
        let run = Uuid::new_v4();
        let runs = RunStates::from([(run, (RunState::Failed, Some(RunOutcome::Denied)))]);
        let v = serde_json::to_value(view(&record(Some(run)), &runs, false)).expect("json");
        assert_eq!(
            (&v["run_status"], &v["run_outcome"]),
            (&json!("failed"), &json!("denied"))
        );
        assert!(v.get("body").is_none());
        // A run not (or no longer) there, and no run at all: both null.
        for d in [record(Some(Uuid::new_v4())), record(None)] {
            let v = serde_json::to_value(view(&d, &runs, true)).expect("json");
            assert_eq!(
                (&v["run_status"], &v["run_outcome"]),
                (&Value::Null, &Value::Null)
            );
        }
    }
}
