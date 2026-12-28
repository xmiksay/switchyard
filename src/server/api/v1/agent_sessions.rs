//! A session agent's sessions over the bearer API (roadmap Fáze 8, Rozhodnutí 8):
//!
//! | Method | Path | |
//! |---|---|---|
//! | `GET` | `/api/v1/agents/{agent}/sessions/{id}` | the session: state, runs, messages (`read`) |
//! | `POST` | `/api/v1/agents/{agent}/sessions/{id}/messages` | `{text}` → `202`; an ended session continues (`write`) |
//! | `GET` | `/api/v1/agents/{agent}/sessions/{id}/events` | SSE of its current run (`read`) |
//! | `POST` | `/api/v1/agents/{agent}/sessions/{id}/stop` | Stop: its run is cancelled, `202` (`write`) |
//!
//! Without the right — or for an agent or session that does not exist — every route answers the
//! same `404 {"error":"not_found"}`. A message: `413 message_too_large`, `429 session_busy` (ten
//! wait already), `409 session_not_resumable` / `session_definition_changed`, and a continuation's
//! start-time limits (`409 agent_busy`, `429 daily_budget_exceeded`).
//!
//! The `202` body is `{message_id, seq, run_id, continued}`: `continued: false` — the live run
//! `run_id` took it; `true` — it started the continuation `run_id`. A message taken by a live
//! run that the idle timeout ended before it opened a turn is answered by a continuation the
//! server starts for its author (`runtime::agent_session_resume`), so `run_id` is then not the
//! run that answers it — the session's `messages[].run_id` is.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::json;
use uuid::Uuid;

use crate::server::api::agent_sessions_core::{self as core, Found};
use crate::server::identity::Caller;
use crate::server::state::AppState;
use crate::store::RunChannel;

/// The caller and the session, or the response to give.
async fn load(
    state: &AppState,
    headers: &HeaderMap,
    agent: &str,
    id: &str,
) -> Result<(Caller, Found), Box<Response>> {
    let caller = super::bearer(state, headers)
        .await
        .map_err(|r| Box::new(r.into_response()))?;
    let id: Uuid = id.parse().map_err(|_| Box::new(super::not_found()))?;
    match core::find(state, &caller, agent, id).await {
        Ok(Some(found)) => Ok((caller, found)),
        Ok(None) => Err(Box::new(super::not_found())),
        Err(e) => {
            tracing::error!(error = %e, "api v1: reading a session failed");
            Err(Box::new(super::internal()))
        }
    }
}

pub(super) async fn get_session(
    State(state): State<AppState>,
    Path((agent, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let (_, found) = match load(&state, &headers, &agent, &id).await {
        Ok(l) if l.1.can_read => l,
        Ok(_) => return super::not_found(),
        Err(r) => return *r,
    };
    match core::view(&state, &found).await {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(_) => super::internal(),
    }
}

pub(super) async fn message(
    State(state): State<AppState>,
    Path((agent, id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (caller, found) = match load(&state, &headers, &agent, &id).await {
        Ok(l) if l.1.can_write => l,
        Ok(_) => return super::not_found(),
        Err(r) => return *r,
    };
    let text = match core::message_text(&body) {
        Ok(t) => t,
        Err((status, v)) => return (status, Json(v)).into_response(),
    };
    let from = core::send_as(&caller, RunChannel::Http);
    let sent =
        crate::runtime::agent_session_send::send(state.executor(), &found.session, &text, from)
            .await;
    let (status, v) = core::sent_response(sent);
    (status, Json(v)).into_response()
}

pub(super) async fn events(
    State(state): State<AppState>,
    Path((agent, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let (caller, found) = match load(&state, &headers, &agent, &id).await {
        Ok(l) if l.1.can_read => l,
        Ok(_) => return super::not_found(),
        Err(r) => return *r,
    };
    match found.session.current_run_id {
        Some(run) => super::runs::events_of(&state, &caller, run).await,
        None => super::not_found(),
    }
}

pub(super) async fn stop(
    State(state): State<AppState>,
    Path((agent, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let found = match load(&state, &headers, &agent, &id).await {
        Ok((_, f)) if f.can_write => f,
        Ok(_) => return super::not_found(),
        Err(r) => return *r,
    };
    match core::stop(&state, &found.session).await {
        Ok(run) => (
            StatusCode::ACCEPTED,
            Json(json!({"session_id": found.session.id, "run_id": run})),
        )
            .into_response(),
        Err(_) => super::internal(),
    }
}
