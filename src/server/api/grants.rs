//! `GET /api/grants?kind=mcp|trigger`, `DELETE /api/grants/{id}` — the signed-in user's own MCP
//! grants ("MCP clients" in the UI: which clients act on their behalf) and their trigger grant
//! (Fáze 3: their personal hooks and schedules may act as them), and revoking one. Revoking
//! deletes the grant (its sealed refresh token with it), which cascades its OAuth codes and
//! tokens away, and forgets every token minted from it. Never another user's grant: a foreign id
//! is "not found". `GET /api/grants/trigger/start` begins the trigger grant's OIDC round
//! (`server::trigger_grant`).

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{delete, get};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::server::state::AppState;

use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/grants", get(list))
        .route("/grants/trigger/start", get(start_trigger))
        .route("/grants/{id}", delete(revoke))
}

#[derive(Debug, Deserialize)]
pub struct GrantQuery {
    #[serde(default)]
    kind: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct GrantView {
    id: Uuid,
    kind: String,
    client_name: Option<String>,
    created_at: DateTime<Utc>,
    last_refreshed_at: Option<DateTime<Utc>>,
}

async fn list(
    State(state): State<AppState>,
    caller: Caller,
    Query(q): Query<GrantQuery>,
) -> Result<Json<Vec<GrantView>>, ApiError> {
    let kind = q.kind.as_deref().unwrap_or("mcp");
    if kind != "mcp" && kind != "trigger" {
        return Err(ApiError::BadRequest(
            "only kind=mcp and kind=trigger are listed".into(),
        ));
    }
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
            id: g.id,
            kind: g.kind,
            client_name,
            created_at: g.created_at,
            last_refreshed_at: g.last_refreshed_at,
        });
    }
    Ok(Json(out))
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
        .filter(|g| g.user_id == caller.id() && (g.kind == "mcp" || g.kind == "trigger"));
    if mine.is_none() {
        return Err(ApiError::NotFound("grant not found".into()));
    }
    state.tokens.purge_grant(id);
    grants.delete(id).await.map_err(ApiError::from_store)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Starts the trigger grant's OIDC round for the signed-in user (a browser navigation).
async fn start_trigger(
    State(state): State<AppState>,
    caller: Caller,
) -> Result<axum::response::Response, ApiError> {
    let Some(oidc_cfg) = state.cfg.oidc.clone() else {
        return Err(ApiError::BadRequest(
            "a trigger grant needs the OIDC login (SY_OIDC_*)".into(),
        ));
    };
    let user = state
        .stores()
        .user()
        .get_by_id(caller.id())
        .await
        .map_err(ApiError::from_store)?
        .ok_or(ApiError::Internal)?;
    if user.oidc_subject.is_none() {
        return Err(ApiError::BadRequest(
            "only an account signed in through OIDC can delegate".into(),
        ));
    }
    let round = crate::server::trigger_grant::TriggerGrantRound {
        user_id: caller.id(),
        interactive: false,
    };
    Ok(crate::server::trigger_grant::start(&state, &oidc_cfg, round, user.email.as_deref()).await)
}
