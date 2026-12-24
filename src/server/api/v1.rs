//! `/api/v1/*` — the endpoint HTTP API of Fáze 2d. Only its authentication exists yet: bearer
//! only (`server::auth::authenticate_bearer`), never the session cookie (design §2: the cookie is
//! the SPA's, for the admin API). Without a valid bearer every path answers `401` with the RFC
//! 9728 challenge; with one, `404` until 2d adds routes.

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::any;

use crate::server::auth::authenticate_bearer;
use crate::server::state::AppState;

/// Explicit catch-all routes rather than a nested fallback: a fallback inside a router nested
/// twice (`/` → `/api` → `/v1`) is not consulted, the SPA's would answer instead.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/v1", any(fallback))
        .route("/v1/{*rest}", any(fallback))
}

async fn fallback(State(state): State<AppState>, headers: HeaderMap) -> Response {
    match authenticate_bearer(&state, &headers).await {
        Ok(_) => (StatusCode::NOT_FOUND, "no such endpoint API yet").into_response(),
        Err(challenge) => {
            let mut response = (StatusCode::UNAUTHORIZED, "bearer token required").into_response();
            if let Ok(value) = HeaderValue::from_str(&challenge.www_authenticate) {
                response
                    .headers_mut()
                    .insert(header::WWW_AUTHENTICATE, value);
            }
            response
        }
    }
}
