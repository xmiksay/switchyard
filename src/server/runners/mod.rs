//! The server's side of its runners (roadmap Fáze 6): `GET /runner/connect` — the runner's token
//! in the `Authorization` header only (never the query: URIs end up in logs), checked before the
//! WebSocket upgrade (unknown, revoked or expired token, a personal runner while personal runners
//! are off or whose owner no longer passes `principal::load_principal` → `401`, no upgrade) —
//! then one session per runner ([`session`]); the sweep that ends lost leases and untrusted
//! runners ([`supervisor`]). A k8s job's pod connects here too, with its one-shot job token
//! (`sy_job_…`, Fáze 9): checked against the pool's tokens, spent by its `hello`.

pub mod session;
pub mod supervisor;

use axum::extract::State;
use axum::extract::ws::WebSocketUpgrade;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::authz::EndpointGrants;
use crate::model::Runner;

use super::state::AppState;

/// Whether `runner` may be connected right now (besides its token): a personal one only while
/// personal runners are on and its owner passes the gate.
pub async fn trusted(state: &AppState, runner: &Runner) -> bool {
    if !runner.usable(chrono::Utc::now()) {
        return false;
    }
    let Some(owner) = runner.scope.owner_id() else {
        return true;
    };
    if !state.cfg.runners.personal {
        return false;
    }
    matches!(
        super::principal::load_principal(&state.stores(), &state.cfg, owner, EndpointGrants::All)
            .await,
        Ok(Some(_))
    )
}

pub async fn connect(
    State(state): State<AppState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim);
    let unauthorized = || (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    let Some(token) = token else {
        return unauthorized();
    };
    if token.starts_with(crate::k8s::tokens::JOB_TOKEN_PREFIX) {
        return job_connect(state, token.to_owned(), ws).await;
    }
    let resolved = match state.stores().runner().resolve(token).await {
        Ok(Some(r)) => r,
        Ok(None) => return unauthorized(),
        Err(e) => {
            tracing::error!(error = %e, "runner connect: resolving the token failed");
            return (StatusCode::INTERNAL_SERVER_ERROR, "internal error").into_response();
        }
    };
    if !trusted(&state, &resolved.runner).await {
        return unauthorized();
    }
    if resolved.pending {
        // It connects with the renewed token: it was stored, only the ack was lost.
        if let Err(e) = state.stores().runner().promote(resolved.runner.id).await {
            tracing::error!(error = %e, "runner connect: promoting the renewed token failed");
        }
    }
    let max =
        crate::runner::protocol::max_message_bytes(state.cfg.commands.max_output_bytes as u64);
    ws.max_message_size(max as usize)
        .max_frame_size(max as usize)
        .on_upgrade(move |socket| session::run(state, resolved.runner, socket))
}

/// `/runner/connect` with a k8s job token (Fáze 9): unspent, unexpired, and its pool trusted —
/// else `401`, no upgrade. The `hello` spends it.
async fn job_connect(state: AppState, token: String, ws: WebSocketUpgrade) -> Response {
    let unauthorized = || (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    let Some(k8s) = state.k8s.clone() else {
        return unauthorized();
    };
    let (Some(_lease), Some(pool_id)) = (k8s.tokens.peek(&token), k8s.pool_id()) else {
        return unauthorized();
    };
    let pool = match state.stores().runner().get(pool_id).await {
        Ok(Some(pool)) if pool.k8s && trusted(&state, &pool).await => pool,
        Ok(_) => return unauthorized(),
        Err(e) => {
            tracing::error!(error = %e, "runner connect: loading the k8s pool failed");
            return (StatusCode::INTERNAL_SERVER_ERROR, "internal error").into_response();
        }
    };
    let max =
        crate::runner::protocol::max_message_bytes(state.cfg.commands.max_output_bytes as u64);
    ws.max_message_size(max as usize)
        .max_frame_size(max as usize)
        .on_upgrade(move |socket| session::run_job(state, pool, token, socket))
}
