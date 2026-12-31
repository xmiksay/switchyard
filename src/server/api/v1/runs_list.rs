//! `GET /api/v1/runs` (issue #79) — the run log under the list contract of #64, a thin adapter
//! over `server::api::runs_query::visible_runs`: the same `SPEC` (facets `scope`, `endpoint`,
//! `status`, `outcome`; no `q`, no `tag`), the same SQL with the caller's `run_visibility` in
//! its `WHERE`, so neither the page nor `total` holds a run `/api/v1/runs/{id}` would not show.
//! A refusal for something the caller may not see is `404 not_found`, like everywhere in v1; the
//! list adds the #64 contract's `400 {"error": "…"}` for a malformed query.
//!
//! `GET /api/v1/facets/runs/{field}` (#80) is its `endpoint` facet's values over the same rows
//! (`api::list_facets`); `runs` is the one list `/api/v1` has, any other is `404`.

use axum::Json;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Serialize;

use crate::server::api::list_facets::{Params, values_as};
use crate::server::api::list_query::ListQuery;
use crate::server::api::runs::{SPEC, visible_runs};
use crate::server::error::ApiError;
use crate::server::identity::Caller;
use crate::server::state::AppState;

use super::runs::summary_view_v1;

pub(super) async fn list(
    State(state): State<AppState>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    answer(&state, &headers, "listing runs", async |caller| {
        let q = ListQuery::from_raw(&SPEC, raw.as_deref())?;
        let (runs, total) = visible_runs(&state, &caller, &q).await?;
        Ok(q.page(runs.iter().map(summary_view_v1).collect::<Vec<_>>(), total))
    })
    .await
}

pub(super) async fn facets(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((list, field)): Path<(String, String)>,
    RawQuery(raw): RawQuery,
) -> Response {
    answer(&state, &headers, "run facet values", async |caller| {
        if list != "runs" {
            return Err(ApiError::NotFound(format!("list {list:?}")));
        }
        values_as(&state, &caller, &list, &field, Params::Raw(raw.as_deref())).await
    })
    .await
}

/// The bearer's caller, then `body`'s value as `200`: the contract's `400` for a malformed query
/// (`run_filter`'s refusal of a malformed `endpoint` slug included), `404` for anything the
/// caller may not see, as everywhere in v1.
async fn answer<T: Serialize>(
    state: &AppState,
    headers: &HeaderMap,
    what: &'static str,
    body: impl AsyncFnOnce(Caller) -> Result<T, ApiError>,
) -> Response {
    let caller = match super::bearer(state, headers).await {
        Ok(c) => c,
        Err(r) => return r.into_response(),
    };
    match body(caller).await {
        Ok(value) => (StatusCode::OK, Json(value)).into_response(),
        Err(e @ ApiError::BadRequest(_)) => e.into_response(),
        Err(ApiError::NotFound(_) | ApiError::Forbidden(_)) => super::not_found(),
        Err(e) => {
            tracing::error!(error = ?e, what, "api v1: a run list failed");
            super::internal()
        }
    }
}
