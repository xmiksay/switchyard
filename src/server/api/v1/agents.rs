//! `POST /api/v1/agents/{agent}?wait=<seconds>` (roadmap Fáze 7, 8): starts an agent (`channel =
//! http`) with `{prompt?, skill?, vars?}`. A oneshot waits like a tool call — `200` with the
//! result when it ended in time, else `202` + `Location: /api/v1/runs/{id}`. A session agent
//! (Fáze 8) answers `202 {session_id, run_id, status}` + `Location:
//! /api/v1/agents/{agent}/sessions/{id}` — or, within `wait`, `200` with the session once its
//! first turn ended (or it ended). Every refusal comes before a run exists: `404
//! {"error":"not_found"}` for an agent that does not exist or the caller may not start
//! (`authz::can_start_agent`), `400` for a bad body, `409 agent_busy`, `429
//! daily_budget_exceeded`, `422` for an agent that does not plan. Reading the run (or the session)
//! afterwards takes `agent.<slug>.read` (or `admin`, or owning a personal agent) — starting it is
//! not enough.

use std::time::Instant;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::model::SessionPhase;
use crate::server::api::agent_sessions_core::{self as core, StartError};
use crate::server::identity::Caller;
use crate::server::state::AppState;
use crate::store::RunChannel;

use super::call::CallQuery;

pub(super) fn refusal(status: StatusCode, error: &str, message: String) -> Response {
    (status, Json(json!({"error": error, "message": message}))).into_response()
}

pub(super) fn start_refusal(e: StartError) -> Response {
    match e {
        StartError::NotFound => super::not_found(),
        StartError::BadArgs(m) => refusal(StatusCode::BAD_REQUEST, "invalid_arguments", m),
        StartError::Invalid(m) => refusal(StatusCode::UNPROCESSABLE_ENTITY, "agent_invalid", m),
        StartError::Limit(kind, m) => {
            let status = match kind {
                "agent_busy" => StatusCode::CONFLICT,
                "daily_budget_exceeded" => StatusCode::TOO_MANY_REQUESTS,
                _ => StatusCode::UNPROCESSABLE_ENTITY,
            };
            refusal(status, kind, m)
        }
        StartError::NotASession | StartError::Internal => super::internal(),
    }
}

pub(super) async fn start(
    State(state): State<AppState>,
    Path(agent): Path<String>,
    Query(q): Query<CallQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let caller = match super::bearer(&state, &headers).await {
        Ok(c) => c,
        Err(r) => return r.into_response(),
    };
    let args = match super::call::parse_args(&body) {
        Ok(a) => a,
        Err(message) => return refusal(StatusCode::BAD_REQUEST, "invalid_arguments", message),
    };
    match core::start_agent(&state, &caller, &agent, args, RunChannel::Http, false).await {
        Err(e) => start_refusal(e),
        Ok(started) if !started.session => {
            super::call::answer(&state, started.handle, q.wait).await
        }
        Ok(started) => session_answer(&state, &caller, &agent, started.handle, q.wait).await,
    }
}

/// A started session: `200` with it once its first turn ended (or it ended) within `wait`, else
/// `202` + its `Location` — at once for a caller who may start it but not read it (`202` as soon
/// as it settled, or when they may not see it at all). A run that ended without a session
/// (refused arguments) is a run.
async fn session_answer(
    state: &AppState,
    caller: &Caller,
    agent: &str,
    mut handle: crate::runtime::registry::RunHandle,
    wait: Option<u64>,
) -> Response {
    let id = handle.id();
    let until = Instant::now() + super::call::wait_for(wait, state.cfg.api_max_wait);
    loop {
        let found = match core::find(state, caller, agent, id).await {
            Ok(f) => f,
            Err(e) => {
                tracing::error!(error = %e, "api v1: reading a session failed");
                return super::internal();
            }
        };
        let Some(found) = found else {
            // The caller may start the agent but neither read nor write its session: they get
            // its id (`202`), never its content. Without a session row the run ended before
            // writing one (refused arguments): that run's result, like a oneshot's.
            let row = match state.stores().agent_session().get(id).await {
                Ok(r) => r,
                Err(e) => {
                    tracing::error!(error = %e, "api v1: reading a session failed");
                    return super::internal();
                }
            };
            if row.is_none()
                && let Some(result) = handle.wait(Some(std::time::Duration::ZERO)).await
            {
                return (StatusCode::OK, Json(super::call::result_view(&result))).into_response();
            }
            break;
        };
        let settled = matches!(
            found.session.phase,
            SessionPhase::WaitingInput | SessionPhase::Ended
        );
        if settled && found.can_read {
            return match core::view(state, &found).await {
                Ok(v) => (StatusCode::OK, Json(v)).into_response(),
                Err(_) => super::internal(),
            };
        }
        // Settled but not readable (a write-only caller), or out of time: `202`.
        if settled || Instant::now() >= until {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let mut response = (
        StatusCode::ACCEPTED,
        Json(json!({"session_id": id, "run_id": id, "status": "running"})),
    )
        .into_response();
    let location = format!("/api/v1/agents/{agent}/sessions/{id}");
    if let Ok(location) = HeaderValue::from_str(&location) {
        response.headers_mut().insert(header::LOCATION, location);
    }
    response
}
