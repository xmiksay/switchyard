//! `GET /api/tags` — the tag vocabulary, read-only (tags have no independent identity to write;
//! they're created implicitly by whatever api_call/script first uses them — see `store::tag`).
//! Only tags used by an api_call or script in a scope the caller can read are listed.

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};

use crate::server::state::AppState;

use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new().route("/tags", get(list))
}

/// Shared with the MCP control plane's `tag.list`.
pub(crate) async fn list_visible(
    state: &AppState,
    caller: &Caller,
) -> Result<Vec<String>, ApiError> {
    let scopes = super::access::visible_scopes(state, caller, None).await?;
    let tags = state
        .stores()
        .tag()
        .list_in(&scopes)
        .await
        .map_err(ApiError::from_store)?;
    Ok(tags.into_iter().map(|t| t.0.into_string()).collect())
}

async fn list(
    State(state): State<AppState>,
    caller: Caller,
) -> Result<Json<Vec<String>>, ApiError> {
    Ok(Json(list_visible(&state, &caller).await?))
}
