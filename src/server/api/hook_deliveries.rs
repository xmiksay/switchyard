//! A hook's deliveries (roadmap Fáze 3): `GET /api/hooks/{slug}/deliveries[/{id}]` for whoever
//! reviews the hook (`admin`, `hook.<slug>.review`, the owner), `POST …/{id}/redeliver` for whoever
//! manages it — a new production attempt with the hook's own identity — and `POST
//! /api/hooks/{slug}/replay`, a test run of its script with a delivery as `event()`
//! ([`super::replay`]).

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::model::TriggerKind;
use crate::server::state::AppState;
use crate::store::DeliveryRecord;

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
    error: Option<String>,
    finished_at: Option<String>,
    /// Only on the single-delivery route.
    #[serde(skip_serializing_if = "Option::is_none")]
    headers: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<Value>,
}

fn view(d: &DeliveryRecord, full: bool) -> DeliveryView {
    DeliveryView {
        id: d.id,
        delivery_id: d.delivery_id.clone(),
        event_type: d.event_type.clone(),
        received_at: d.received_at.to_rfc3339(),
        status: d.status.clone(),
        attempts: d.attempts,
        next_attempt_at: d.next_attempt_at.map(|t| t.to_rfc3339()),
        run_id: d.run_id,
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
    triggers::review(caller, TriggerKind::Hook, &hook.slug, &hook.scope)?;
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
    triggers::review(&caller, TriggerKind::Hook, &hook.slug, &hook.scope)?;
    let rows = state
        .stores()
        .delivery()
        .list(hook.id, q.limit.unwrap_or(50).min(500))
        .await
        .map_err(ApiError::from_store)?;
    Ok(Json(rows.iter().map(|d| view(d, false)).collect()))
}

async fn get_one(
    State(state): State<AppState>,
    caller: Caller,
    Path((slug, id)): Path<(String, Uuid)>,
) -> Result<Json<DeliveryView>, ApiError> {
    let d = reviewed(&state, &caller, &slug, id).await?;
    Ok(Json(view(&d, true)))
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
