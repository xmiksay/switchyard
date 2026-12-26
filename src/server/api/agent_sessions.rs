//! The SPA's session routes (roadmap Fáze 8): the cookie mirror of `/api/v1/agents/{agent}/
//! sessions/…`, over the same functions (`agent_sessions_core`).
//!
//! | Method | Path | |
//! |---|---|---|
//! | `GET` | `/api/agents/{slug}/sessions` | the agent's sessions, newest first (`agent.<slug>.read`) |
//! | `POST` | `/api/agents/{slug}/sessions` | starts one: `{prompt?, skill?, vars?}` → `{session_id, run_id}` |
//! | `GET` | `/api/agents/{slug}/sessions/{id}` | the session (`read` or `write`) |
//! | `POST` | `/api/agents/{slug}/sessions/{id}/messages` | `{text}` (`write`) |
//! | `POST` | `/api/agents/{slug}/sessions/{id}/stop` | Stop (`write`) |
//!
//! The transcript is the runs' live output (`GET /api/runs/{id}/output?stream=chat,input`).

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::model::Slug;
use crate::server::state::AppState;
use crate::store::RunChannel;

use super::agent_sessions_core::{self as core, Found, StartError};
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/agents/{slug}/sessions", get(list).post(start))
        .route("/agents/{slug}/sessions/{id}", get(get_one))
        .route("/agents/{slug}/sessions/{id}/messages", post(message))
        .route("/agents/{slug}/sessions/{id}/stop", post(stop))
}

#[derive(Debug, Deserialize)]
struct ListQuery {
    limit: Option<u64>,
}

async fn list(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    let missing = || ApiError::NotFound(format!("agent {slug:?} not found"));
    let parsed: Slug = slug.parse().map_err(|_| missing())?;
    let scope = state
        .stores()
        .agent()
        .scope_of(&parsed)
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(missing)?;
    if !crate::authz::can_read_agent_run(&caller.principal, &scope, &parsed) {
        return Err(missing());
    }
    let sessions = state
        .stores()
        .agent_session()
        .list(parsed.as_str(), scope, q.limit.unwrap_or(50).min(200))
        .await
        .map_err(ApiError::from_store)?;
    Ok(Json(json!(sessions)))
}

pub(super) fn start_error(e: StartError) -> Response {
    let (status, v) = match e {
        StartError::NotFound => (StatusCode::NOT_FOUND, json!({"error": "not_found"})),
        StartError::BadArgs(m) => (
            StatusCode::BAD_REQUEST,
            json!({"error": "invalid_arguments", "message": m}),
        ),
        StartError::Invalid(m) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({"error": "agent_invalid", "message": m}),
        ),
        StartError::Limit(kind, m) => {
            let status = match kind {
                "agent_busy" => StatusCode::CONFLICT,
                "daily_budget_exceeded" => StatusCode::TOO_MANY_REQUESTS,
                _ => StatusCode::UNPROCESSABLE_ENTITY,
            };
            (status, json!({"error": kind, "message": m}))
        }
        StartError::NotASession => (
            StatusCode::CONFLICT,
            json!({"error": "not_a_session", "message": "this agent is a oneshot"}),
        ),
        StartError::Internal => (
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": "internal"}),
        ),
    };
    (status, Json(v)).into_response()
}

async fn start(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Json(args): Json<Value>,
) -> Response {
    let args = match args {
        Value::Null => json!({}),
        v => v,
    };
    match core::start_agent(&state, &caller, &slug, args, RunChannel::Http, true).await {
        Err(e) => start_error(e),
        Ok(s) => {
            let id = s.handle.id();
            let v = json!({"session_id": id, "run_id": id});
            (StatusCode::ACCEPTED, Json(v)).into_response()
        }
    }
}

async fn found(
    state: &AppState,
    caller: &Caller,
    slug: &str,
    id: &str,
    write: bool,
) -> Result<Found, ApiError> {
    let missing = || ApiError::NotFound(format!("session {id} not found"));
    let id: Uuid = id.parse().map_err(|_| missing())?;
    let f = core::find(state, caller, slug, id)
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(missing)?;
    if (write && !f.can_write) || (!write && !f.can_read) {
        return Err(missing());
    }
    Ok(f)
}

async fn get_one(
    State(state): State<AppState>,
    caller: Caller,
    Path((slug, id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let f = found(&state, &caller, &slug, &id, false).await?;
    Ok(Json(
        core::view(&state, &f).await.map_err(ApiError::from_store)?,
    ))
}

async fn message(
    State(state): State<AppState>,
    caller: Caller,
    Path((slug, id)): Path<(String, String)>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let f = found(&state, &caller, &slug, &id, true).await?;
    let text = match core::message_text(&body) {
        Ok(t) => t,
        Err((status, v)) => return Ok((status, Json(v)).into_response()),
    };
    let from = core::send_as(&caller, RunChannel::Http);
    let sent =
        crate::runtime::agent_session_send::send(state.executor(), &f.session, &text, from).await;
    let (status, v) = core::sent_response(sent);
    Ok((status, Json(v)).into_response())
}

async fn stop(
    State(state): State<AppState>,
    caller: Caller,
    Path((slug, id)): Path<(String, String)>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let f = found(&state, &caller, &slug, &id, true).await?;
    let run = core::stop(&state, &f.session)
        .await
        .map_err(ApiError::from_store)?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({"session_id": f.session.id, "run_id": run})),
    ))
}
