//! `/api/v1/*` — the endpoint HTTP API (roadmap 2d, design §9). Bearer only
//! (`server::auth::authenticate_bearer`), never the session cookie (design §2: the cookie is the
//! SPA's, for the admin API). Without a valid bearer every path answers `401` with the RFC 9728
//! challenge.
//!
//! | Method | Path | |
//! |---|---|---|
//! | `POST` | `/api/v1/{endpoint}/{tool}?wait=<s>` | runs the tool: `200` with the result, or `202` + `Location` once `wait` passes |
//! | `GET` | `/api/v1/runs` | the runs the caller may read, under the list contract (#79, `runs_list.rs`) |
//! | `GET` | `/api/v1/facets/runs/{field}` | the run list's `endpoint` facet values (#80) |
//! | `GET` | `/api/v1/runs/{id}` | the run, its children |
//! | `GET` | `/api/v1/runs/{id}/events` | SSE: `call`, `child`, `done` |
//! | `POST` | `/api/v1/runs/{id}/cancel` | its initiator or an admin, `202` |
//! | `GET` | `/api/v1/{endpoint}/openapi.json` | OpenAPI 3.1 of the tools the caller sees |
//! | `POST` | `/api/v1/agents/{agent}?wait=<s>` | starts an agent (`agents.rs`) |
//! | `*` | `/api/v1/agents/{agent}/sessions/{id}[/messages\|/events\|/stop]` | a session (`agent_sessions.rs`, Fáze 8) |
//!
//! An unknown endpoint, a missing right, a token's grant miss and an unknown (or hidden) tool all
//! answer the same `404 {"error": "not_found"}` — a refusal for something the caller may not see
//! is always that; the run list adds the #64 contract's `400` for a malformed query. A finished
//! run is a `200` whatever its outcome (R2d/T12) — `4xx` only before a run exists.

mod agent_sessions;
mod agents;
mod call;
mod openapi;
mod openapi_list;
mod runs;
mod runs_list;

use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use serde_json::json;

use crate::authz::{self, EndpointRef, Verb};
use crate::model::Slug;
use crate::resolve::EndpointPlan;
use crate::server::auth::{BearerChallenge, authenticate_bearer};
use crate::server::identity::Caller;
use crate::server::state::AppState;

/// Explicit routes plus explicit catch-alls rather than a nested fallback: a fallback inside a
/// router nested twice (`/` → `/api` → `/v1`) is not consulted, the SPA's would answer instead.
/// The catch-alls repeat the parameter names: the router refuses two shapes at one position.
pub fn router() -> Router<AppState> {
    Router::new()
        // Another method on a known path still authenticates first: `401` before anything.
        .route("/v1/runs", get(runs_list::list).fallback(fallback))
        .route(
            "/v1/facets/{list}/{field}",
            get(runs_list::facets).fallback(fallback),
        )
        .route("/v1/runs/{id}", get(runs::get_run).fallback(fallback))
        .route("/v1/runs/{id}/events", get(runs::events).fallback(fallback))
        .route(
            "/v1/runs/{id}/cancel",
            post(runs::cancel).fallback(fallback),
        )
        .route(
            "/v1/{endpoint}/openapi.json",
            get(openapi::document).fallback(fallback),
        )
        .route("/v1/agents/{agent}", post(agents::start).fallback(fallback))
        .route(
            "/v1/agents/{agent}/sessions/{id}",
            get(agent_sessions::get_session).fallback(fallback),
        )
        .route(
            "/v1/agents/{agent}/sessions/{id}/messages",
            post(agent_sessions::message).fallback(fallback),
        )
        .route(
            "/v1/agents/{agent}/sessions/{id}/events",
            get(agent_sessions::events).fallback(fallback),
        )
        .route(
            "/v1/agents/{agent}/sessions/{id}/stop",
            post(agent_sessions::stop).fallback(fallback),
        )
        .route("/v1/{endpoint}/{tool}", post(call::call).fallback(fallback))
        .route("/v1", any(fallback))
        .route("/v1/", any(fallback))
        .route("/v1/{endpoint}", any(fallback))
        .route("/v1/{endpoint}/{tool}/{*rest}", any(fallback))
}

async fn fallback(State(state): State<AppState>, headers: HeaderMap) -> Response {
    match authenticate_bearer(&state, &headers).await {
        Ok(_) => not_found(),
        Err(challenge) => unauthorized(challenge),
    }
}

/// Why a request is answered before any run exists.
enum Refusal {
    Unauthorized(BearerChallenge),
    NotFound,
    Internal,
    /// The endpoint exists and may be called, but does not plan.
    EndpointInvalid,
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        match self {
            Refusal::Unauthorized(c) => unauthorized(c),
            Refusal::NotFound => not_found(),
            Refusal::Internal => internal(),
            Refusal::EndpointInvalid => (
                StatusCode::UNPROCESSABLE_ENTITY,
                axum::Json(json!({"error": "endpoint_invalid"})),
            )
                .into_response(),
        }
    }
}

/// The bearer's caller, or the `401` to answer with.
async fn bearer(state: &AppState, headers: &HeaderMap) -> Result<Caller, Refusal> {
    let caller = authenticate_bearer(state, headers)
        .await
        .map(|c| c.caller)
        .map_err(Refusal::Unauthorized)?;
    // A run token reaches only `/mcp/{endpoint}` (Fáze 7): here it is as unknown as anything.
    if caller.kind == crate::server::identity::CallerKind::RunToken {
        return Err(Refusal::NotFound);
    }
    Ok(caller)
}

fn unauthorized(challenge: BearerChallenge) -> Response {
    let mut response = (
        StatusCode::UNAUTHORIZED,
        axum::Json(json!({"error": "unauthorized"})),
    )
        .into_response();
    if let Ok(value) = HeaderValue::from_str(&challenge.www_authenticate) {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, value);
    }
    response
}

/// The one refusal for everything the caller may not see.
fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        axum::Json(json!({"error": "not_found"})),
    )
        .into_response()
}

fn internal() -> Response {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        axum::Json(json!({"error": "internal"})),
    )
        .into_response()
}

/// The plan of `endpoint` if `caller` may call it — the same check `/mcp/{slug}` makes.
async fn callable_plan(
    state: &AppState,
    caller: &Caller,
    endpoint: &str,
) -> Result<Arc<EndpointPlan>, Refusal> {
    let slug: Slug = endpoint.parse().map_err(|_| Refusal::NotFound)?;
    let stores = state.stores();
    let scope = match stores.endpoint().scope_of(&slug).await {
        Ok(Some(scope)) => scope,
        Ok(None) => return Err(Refusal::NotFound),
        Err(e) => {
            tracing::error!(error = %e, "api v1: endpoint scope lookup failed");
            return Err(Refusal::Internal);
        }
    };
    let target = EndpointRef {
        slug: &slug,
        scope: &scope,
    };
    if authz::check(&caller.principal, target, "", Verb::Call).is_err() {
        return Err(Refusal::NotFound);
    }
    state
        .plans
        .get_or_build(&stores, scope, &slug)
        .await
        .map_err(|e| {
            tracing::warn!(error = %e, endpoint = %slug, "api v1: the endpoint does not plan");
            Refusal::EndpointInvalid
        })
}
