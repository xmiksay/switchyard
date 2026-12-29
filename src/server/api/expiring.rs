//! `GET /api/expiring` (#66) — what expires within
//! [`HORIZON_DAYS`](super::expiring_view::HORIZON_DAYS) days or already has: service
//! tokens, space system tokens, authorization credentials (a never-approved space draft by its
//! draft's expiry), runner tokens and MCP clients' OAuth connections. Read-only; renewing and
//! revoking go through each kind's own routes. Session only, like every `/api` route.
//!
//! **Whose items** is `authz::lists_expiry`: the caller's own personal items, and the space's to
//! an `admin` — never another user's, not even to an admin. Items without an expiry and revoked
//! ones are not listed (they no longer expire); an MCP connection that expired more than
//! `HORIZON_DAYS` ago is not either (`OauthStore::connections`).

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, Duration, Utc};
use uuid::Uuid;

use crate::authz;
use crate::model::{Runner, Scope, ScopeKind};
use crate::server::state::AppState;
use crate::store::{AuthorizationExpiry, OauthConnection, ServiceTokenRecord};

use super::expiring_view::{ExpiringItem, ExpiryReport, HORIZON_DAYS, ItemKind};
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new().route("/expiring", get(report))
}

async fn report(
    State(state): State<AppState>,
    caller: Caller,
) -> Result<Json<ExpiryReport>, ApiError> {
    let now = Utc::now();
    let space = authz::lists_expiry(&caller.principal, &Scope::Space);
    let mine = caller
        .principal
        .personal_scope()
        .filter(|s| authz::lists_expiry(&caller.principal, s));
    let (mut items, personal) = tokio::try_join!(
        async {
            match space {
                true => space_items(&state, now).await,
                false => Ok(Vec::new()),
            }
        },
        async {
            match mine {
                Some(Scope::User(user_id)) => personal_items(&state, user_id, now).await,
                _ => Ok(Vec::new()),
            }
        },
    )?;
    items.extend(personal);
    Ok(Json(ExpiryReport::new(now, items)))
}

async fn space_items(state: &AppState, now: DateTime<Utc>) -> Result<Vec<ExpiringItem>, ApiError> {
    let stores = state.stores();
    let (token_store, authorization_store, runner_store) = (
        stores.service_token(),
        stores.authorization(),
        stores.runner(),
    );
    let (tokens, authorizations, runners) = tokio::try_join!(
        token_store.list_space(),
        authorization_store.expiring(Scope::Space),
        runner_store.list(Scope::Space),
    )
    .map_err(ApiError::from_store)?;
    let mut out = Vec::new();
    tokens_into(
        tokens,
        ItemKind::SpaceToken,
        ScopeKind::Space,
        now,
        &mut out,
    );
    authorizations_into(authorizations, now, &mut out);
    runners_into(runners, now, &mut out);
    Ok(out)
}

async fn personal_items(
    state: &AppState,
    user_id: Uuid,
    now: DateTime<Utc>,
) -> Result<Vec<ExpiringItem>, ApiError> {
    let ttl_days = i32::try_from(crate::server::oauth::ABSOLUTE_FAMILY_TTL_DAYS)
        .map_err(|_| ApiError::Internal)?;
    let expired_since = now - Duration::days(HORIZON_DAYS);
    let stores = state.stores();
    let (token_store, authorization_store, runner_store, oauth_store) = (
        stores.service_token(),
        stores.authorization(),
        stores.runner(),
        stores.oauth(),
    );
    let (tokens, authorizations, runners, connections) = tokio::try_join!(
        token_store.list_for_owner(user_id),
        authorization_store.expiring(Scope::User(user_id)),
        runner_store.list(Scope::User(user_id)),
        oauth_store.connections(user_id, ttl_days, expired_since),
    )
    .map_err(ApiError::from_store)?;
    let mut out = Vec::new();
    tokens_into(
        tokens,
        ItemKind::ServiceToken,
        ScopeKind::Personal,
        now,
        &mut out,
    );
    authorizations_into(authorizations, now, &mut out);
    runners_into(runners, now, &mut out);
    connections_into(connections, now, &mut out);
    Ok(out)
}

fn tokens_into(
    tokens: Vec<ServiceTokenRecord>,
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

fn authorizations_into(
    authorizations: Vec<AuthorizationExpiry>,
    now: DateTime<Utc>,
    out: &mut Vec<ExpiringItem>,
) {
    for a in authorizations {
        out.extend(
            ExpiringItem::new(
                ItemKind::Authorization,
                a.slug.clone(),
                a.slug,
                a.scope.kind(),
                a.expires_at,
                now,
            )
            .map(|i| ExpiringItem {
                authorization_kind: Some(a.kind),
                draft: Some(a.draft),
                ..i
            }),
        );
    }
}

fn runners_into(runners: Vec<Runner>, now: DateTime<Utc>, out: &mut Vec<ExpiringItem>) {
    for r in runners.into_iter().filter(|r| r.revoked_at.is_none()) {
        if let Some(expires_at) = r.token_valid_until() {
            out.extend(ExpiringItem::new(
                ItemKind::Runner,
                r.id.to_string(),
                r.name,
                r.scope.kind(),
                expires_at,
                now,
            ));
        }
    }
}

fn connections_into(
    connections: Vec<OauthConnection>,
    now: DateTime<Utc>,
    out: &mut Vec<ExpiringItem>,
) {
    for c in connections {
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
}
