//! `GET /api/expiring` (#66) — what expires within
//! [`HORIZON_DAYS`](super::expiring_view::HORIZON_DAYS) days or already has: service
//! tokens, space system tokens, authorization credentials (a never-approved space draft by its
//! draft's expiry), runner tokens and MCP clients' OAuth connections. Read-only; renewing and
//! revoking go through each kind's own routes. Session only, like every `/api` route.
//!
//! **Whose items** is `authz::lists_expiry`: the caller's own personal items, and the space's to
//! an `admin` — never another user's, not even to an admin. Items without an expiry and revoked
//! ones are not listed (they no longer expire).

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, Utc};

use crate::authz;
use crate::model::{Scope, ScopeKind};
use crate::server::state::AppState;

use super::expiring_view::{ExpiringItem, ExpiryReport, ItemKind};
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new().route("/expiring", get(report))
}

async fn report(
    State(state): State<AppState>,
    caller: Caller,
) -> Result<Json<ExpiryReport>, ApiError> {
    let now = Utc::now();
    let mut items = Vec::new();
    if authz::lists_expiry(&caller.principal, &Scope::Space) {
        space_items(&state, now, &mut items).await?;
    }
    if let Some(mine) = caller
        .principal
        .personal_scope()
        .filter(|s| authz::lists_expiry(&caller.principal, s))
    {
        personal_items(&state, mine, now, &mut items).await?;
    }
    Ok(Json(ExpiryReport::new(now, items)))
}

async fn space_items(
    state: &AppState,
    now: DateTime<Utc>,
    out: &mut Vec<ExpiringItem>,
) -> Result<(), ApiError> {
    let stores = state.stores();
    let tokens = stores
        .service_token()
        .list_space()
        .await
        .map_err(ApiError::from_store)?;
    tokens_into(tokens, ItemKind::SpaceToken, ScopeKind::Space, now, out);
    for a in super::space_bindings::list_authorizations(state).await? {
        if a.revoked_at.is_some() {
            continue;
        }
        let Some(expires_at) = a.expires_at else {
            continue;
        };
        let draft = a.scope.pending.as_ref().is_some_and(|p| p.state == "new");
        out.extend(
            ExpiringItem::new(
                ItemKind::Authorization,
                a.slug.clone(),
                a.slug,
                ScopeKind::Space,
                expires_at,
                now,
            )
            .map(|i| authorization_item(i, a.kind, draft)),
        );
    }
    runners_into(state, Scope::Space, now, out).await
}

async fn personal_items(
    state: &AppState,
    mine: Scope,
    now: DateTime<Utc>,
    out: &mut Vec<ExpiringItem>,
) -> Result<(), ApiError> {
    let Scope::User(user_id) = mine else {
        return Ok(());
    };
    let stores = state.stores();
    let tokens = stores
        .service_token()
        .list_for_owner(user_id)
        .await
        .map_err(ApiError::from_store)?;
    tokens_into(
        tokens,
        ItemKind::ServiceToken,
        ScopeKind::Personal,
        now,
        out,
    );
    for a in stores
        .authorization()
        .list(mine)
        .await
        .map_err(ApiError::from_store)?
    {
        if a.revoked_at.is_some() {
            continue;
        }
        let Some(expires_at) = a.expires_at else {
            continue;
        };
        let kind = super::authorizations::to_view(&a).kind;
        out.extend(
            ExpiringItem::new(
                ItemKind::Authorization,
                a.slug.as_str().to_owned(),
                a.slug.as_str().to_owned(),
                ScopeKind::Personal,
                expires_at,
                now,
            )
            .map(|i| authorization_item(i, kind, false)),
        );
    }
    runners_into(state, mine, now, out).await?;
    let ttl_days = i32::try_from(crate::server::oauth::ABSOLUTE_FAMILY_TTL_DAYS)
        .map_err(|_| ApiError::Internal)?;
    for c in stores
        .oauth()
        .connections(user_id, ttl_days)
        .await
        .map_err(ApiError::from_store)?
    {
        out.extend(
            ExpiringItem::new(
                ItemKind::McpClient,
                c.client_id.to_string(),
                c.client_name,
                ScopeKind::Personal,
                c.expires_at,
                now,
            )
            .map(|i| ExpiringItem {
                grant_id: c.grant_id,
                ..i
            }),
        );
    }
    Ok(())
}

fn authorization_item(item: ExpiringItem, kind: &'static str, draft: bool) -> ExpiringItem {
    ExpiringItem {
        authorization_kind: Some(kind),
        draft: Some(draft),
        ..item
    }
}

fn tokens_into(
    tokens: Vec<crate::store::ServiceTokenRecord>,
    kind: ItemKind,
    scope: ScopeKind,
    now: DateTime<Utc>,
    out: &mut Vec<ExpiringItem>,
) {
    for t in tokens.into_iter().filter(|t| t.revoked_at.is_none()) {
        if let Some(expires_at) = t.expires_at {
            out.extend(ExpiringItem::new(
                kind,
                t.id.to_string(),
                t.label,
                scope,
                expires_at,
                now,
            ));
        }
    }
}

async fn runners_into(
    state: &AppState,
    scope: Scope,
    now: DateTime<Utc>,
    out: &mut Vec<ExpiringItem>,
) -> Result<(), ApiError> {
    let runners = state
        .stores()
        .runner()
        .list(scope)
        .await
        .map_err(ApiError::from_store)?;
    for r in runners.into_iter().filter(|r| r.revoked_at.is_none()) {
        if let Some(expires_at) = r.token_expires_at {
            out.extend(ExpiringItem::new(
                ItemKind::Runner,
                r.id.to_string(),
                r.name,
                scope.kind(),
                expires_at,
                now,
            ));
        }
    }
    Ok(())
}
