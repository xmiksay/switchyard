//! `GET /api/v1/runs` (issue #79) — the run log under the list contract of #64, a thin adapter
//! over `server::api::runs_query::visible_runs`: the same `SPEC` (facets `scope`, `endpoint`,
//! `status`, `outcome`; no `q`, no `tag`), the same SQL with the caller's `run_visibility` in
//! its `WHERE`, so neither the page nor `total` holds a run `/api/v1/runs/{id}` would not show.
//! A refusal for something the caller may not see is `404 not_found`, like everywhere in v1; the
//! list adds the #64 contract's `400 {"error": "…"}` for a malformed query.

use axum::Json;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};

use crate::server::api::list_query::ListQuery;
use crate::server::api::runs::{SPEC, visible_runs};
use crate::server::error::ApiError;
use crate::server::state::AppState;

use super::runs::summary_view_v1;

pub(super) async fn list(
    State(state): State<AppState>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let caller = match super::bearer(&state, &headers).await {
        Ok(c) => c,
        Err(r) => return r.into_response(),
    };
    let q = match ListQuery::from_raw(&SPEC, raw.as_deref()) {
        Ok(q) => q,
        Err(e) => return e.into_response(),
    };
    match visible_runs(&state, &caller, &q).await {
        Ok((runs, total)) => {
            let page = q.page(runs.iter().map(summary_view_v1).collect::<Vec<_>>(), total);
            (StatusCode::OK, Json(page)).into_response()
        }
        // `run_filter` refuses a malformed `endpoint` slug: still the contract's 400.
        Err(e @ ApiError::BadRequest(_)) => e.into_response(),
        Err(ApiError::NotFound(_) | ApiError::Forbidden(_)) => super::not_found(),
        Err(e) => {
            tracing::error!(error = ?e, "api v1: listing runs failed");
            super::internal()
        }
    }
}
