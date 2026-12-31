//! `GET /api/grants?kind=mcp`, `DELETE /api/grants/{id}` — the signed-in user's own MCP grants
//! ("MCP clients" in the UI: which clients act on their behalf), and revoking one. Revoking
//! deletes the grant (its sealed refresh token with it), which cascades its OAuth codes and
//! tokens away, and forgets every token minted from it. Never another user's grant: a foreign id
//! is "not found".

use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{delete, get};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::Serialize;
use uuid::Uuid;

use crate::server::state::AppState;

use super::list_page::{Listed, apply};
use super::list_query::{ListQuery, Page};
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/grants", get(list))
        .route("/grants/{id}", delete(revoke))
}

#[derive(Debug, Serialize)]
pub struct GrantView {
    /// The grant's UUID as text (the same JSON as a `Uuid`): `q` searches it.
    pub(crate) id: String,
    pub(crate) kind: String,
    pub(crate) client_name: Option<String>,
    pub(crate) created_at: DateTime<Utc>,
    pub(crate) last_refreshed_at: Option<DateTime<Utc>>,
}

async fn list(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(raw): RawQuery,
) -> Result<Json<Page<GrantView>>, ApiError> {
    // `kind` takes only `mcp`, the one kind listed (anything else is `400`).
    let q = ListQuery::from_raw(&GrantView::SPEC, raw.as_deref())?;
    Ok(Json(list_as(&state, &caller, &q).await?))
}

/// The caller's own MCP grants under the list contract.
pub(super) async fn list_as(
    state: &AppState,
    caller: &Caller,
    q: &ListQuery,
) -> Result<Page<GrantView>, ApiError> {
    let kind = "mcp";
    let stores = state.stores();
    let mut out = Vec::new();
    for g in stores
        .grant()
        .list_for_user(caller.id(), kind)
        .await
        .map_err(ApiError::from_store)?
    {
        let client_name = match g.oauth_client_id {
            Some(id) => stores
                .oauth()
                .get_client(id)
                .await
                .map_err(ApiError::from_store)?
                .map(|c| c.client_name),
            None => None,
        };
        out.push(GrantView {
            id: g.id.to_string(),
            kind: g.kind,
            client_name,
            created_at: g.created_at,
            last_refreshed_at: g.last_refreshed_at,
        });
    }
    Ok(apply(q, out))
}

async fn revoke(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let grants = state.stores().grant();
    let mine = grants
        .get(id)
        .await
        .map_err(ApiError::from_store)?
        .filter(|g| g.user_id == caller.id() && g.kind == "mcp");
    if mine.is_none() {
        return Err(ApiError::NotFound("grant not found".into()));
    }
    state.tokens.purge_grant(id);
    grants.delete(id).await.map_err(ApiError::from_store)?;
    Ok(StatusCode::NO_CONTENT)
}
