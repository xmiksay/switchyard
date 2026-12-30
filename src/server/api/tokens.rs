//! `POST/GET /api/tokens`, `DELETE /api/tokens/{id}` — self-service access-token management,
//! the SPA's answer to "I'm signed in, how do I get a token for my agent" (previously only
//! `switchyard token mint` on the CLI, `cli::token`'s own doc). Session-only, same as every route
//! in `server::api` (see this module's parent doc) — a service token can never mint, list or
//! revoke a token, because a token that can issue tokens makes revocation meaningless.
//!
//! **A token is its owner's.** Every route here scopes to `caller.id()` as the token's
//! `owner_id`. [`revoke`] looks a token up by id *and* checks ownership before touching it —
//! someone else's token id comes back [`ApiError::NotFound`], never
//! [`ApiError::Forbidden`], so a caller probing ids learns nothing about which ones exist for
//! another user.
//!
//! **Space system tokens** (`scope: "space"`, roadmap 2d) are an `admin`'s: minted for an explicit
//! list of space endpoints with a mandatory expiry (`422` otherwise), listed with
//! `?scope=space`, revoked by any admin — at once, like a credential (they are not versioned).
//!
//! **The plaintext appears exactly once**, in [`create`]'s own response — see
//! `store::service_token`'s module doc. Nothing here logs it, and [`TokenView`] (used by
//! [`list`]) has no field to put it in, mirroring `store::ServiceTokenRecord`'s own shape.

use std::collections::BTreeSet;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{delete, get};
use axum::{Json, Router};

use crate::model::Slug;
use crate::model::TagKind;
use crate::server::state::AppState;
use crate::store::ServiceTokenRecord;

use super::convert::parse_slug;
use super::list_page::{Listed, page_tagged};
use super::list_query::{ListQuery, Page};
use super::object_tags::Tagged;
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/tokens", get(list).post(create))
        .route("/tokens/{id}", delete(revoke))
}

#[derive(Debug, Deserialize)]
struct TokenCreate {
    label: String,
    /// `space` mints a space system token (admin only, roadmap 2d); omitted: the caller's own.
    #[serde(default)]
    scope: Option<crate::model::ScopeKind>,
    expires_in_days: Option<i64>,
    #[serde(default)]
    endpoints: Vec<String>,
    /// Opts this token into `server::mcp::control` (bare `POST /mcp`) — `false` unless the
    /// caller explicitly asks, mirroring `service_tokens.control_plane`'s own default; never
    /// with `endpoints` (`422`).
    #[serde(default)]
    control_plane: bool,
}

/// No `Debug`: it carries the plaintext token, which must reach only the response (#61).
#[derive(Serialize)]
struct TokenMinted {
    id: Uuid,
    token: String,
    token_prefix: String,
    label: String,
    expires_at: Option<String>,
    endpoints: Vec<String>,
    control_plane: bool,
}

#[derive(Debug, Serialize)]
pub(crate) struct TokenView {
    pub(crate) id: Uuid,
    /// `space` for a space system token, else `personal`.
    pub(crate) scope: &'static str,
    pub(crate) issued_by: Option<Uuid>,
    pub(crate) token_prefix: String,
    pub(crate) label: String,
    pub(crate) created_at: String,
    pub(crate) last_used_at: Option<String>,
    pub(crate) expires_at: Option<String>,
    pub(crate) revoked_at: Option<String>,
    pub(crate) endpoints: Vec<String>,
    pub(crate) control_plane: bool,
}

fn rfc3339(t: DateTime<Utc>) -> String {
    t.to_rfc3339()
}

fn endpoint_slugs(endpoints: &BTreeSet<Slug>) -> Vec<String> {
    endpoints.iter().map(|s| s.as_str().to_owned()).collect()
}

fn to_view(record: ServiceTokenRecord) -> TokenView {
    TokenView {
        id: record.id,
        scope: if record.owner_id.is_none() {
            "space"
        } else {
            "personal"
        },
        issued_by: record.issued_by,
        token_prefix: record.token_prefix,
        label: record.label,
        created_at: rfc3339(record.created_at),
        last_used_at: record.last_used_at.map(rfc3339),
        expires_at: record.expires_at.map(rfc3339),
        revoked_at: record.revoked_at.map(rfc3339),
        endpoints: endpoint_slugs(&record.endpoints),
        control_plane: record.control_plane,
    }
}

/// Parses the wire `endpoints` slug list into the `BTreeSet<Slug>` the store wants. A slug
/// naming no real endpoint is caught by the store itself (`ServiceTokenStore::mint`, which
/// maps it to [`crate::store::StoreError::Conflict`] -> [`ApiError::BadRequest`]) — this only
/// rejects a string that isn't even syntactically a slug.
fn parse_endpoints(raw: &[String]) -> Result<BTreeSet<Slug>, ApiError> {
    raw.iter()
        .map(|s| parse_slug(s).map_err(ApiError::BadRequest))
        .collect()
}

async fn create(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<TokenCreate>,
) -> Result<(StatusCode, Json<TokenMinted>), ApiError> {
    let expires_at = match body.expires_in_days {
        None => None,
        Some(days) if days > 0 => {
            let delta = Duration::try_days(days)
                .ok_or_else(|| ApiError::BadRequest("expires_in_days is out of range".into()))?;
            Some(Utc::now() + delta)
        }
        Some(_) => {
            return Err(ApiError::BadRequest(
                "expires_in_days must be a positive number of days".into(),
            ));
        }
    };
    let endpoints = parse_endpoints(&body.endpoints)?;

    let store = state.stores().service_token();
    let minted = if body.scope == Some(crate::model::ScopeKind::Space) {
        let issuer = space_admin(&caller)?;
        let Some(expires_at) = expires_at else {
            return Err(ApiError::Unprocessable(vec![
                "a space token must expire (expires_in_days)".into(),
            ]));
        };
        if body.control_plane {
            return Err(ApiError::Unprocessable(vec![
                "a space token never reaches the control plane".into(),
            ]));
        }
        store
            .mint_space(Some(issuer), body.label, expires_at, endpoints)
            .await
            .map_err(|e| match e {
                crate::store::StoreError::Conflict(m) => ApiError::Unprocessable(vec![m]),
                other => ApiError::from_store(other),
            })?
    } else {
        if body.control_plane && !endpoints.is_empty() {
            return Err(ApiError::Unprocessable(vec![
                crate::store::CONTROL_PLANE_WITH_GRANTS.into(),
            ]));
        }
        store
            .mint(
                caller.id(),
                body.label,
                expires_at,
                endpoints,
                body.control_plane,
            )
            .await
            .map_err(ApiError::from_store)?
    };

    Ok((
        StatusCode::CREATED,
        Json(TokenMinted {
            id: minted.record.id,
            token: minted.plaintext,
            token_prefix: minted.record.token_prefix,
            label: minted.record.label,
            expires_at: minted.record.expires_at.map(rfc3339),
            endpoints: endpoint_slugs(&minted.record.endpoints),
            control_plane: minted.record.control_plane,
        }),
    ))
}

/// Space tokens are `admin`'s: they are credentials of the space (identity §2, R2c/T7).
fn space_admin(caller: &Caller) -> Result<Uuid, ApiError> {
    match caller.principal.user_id() {
        Some(id) if caller.principal.perms.has(crate::authz::Role::Admin) => Ok(id),
        _ => Err(ApiError::Forbidden(
            "space tokens are issued and managed by an admin".into(),
        )),
    }
}

pub(crate) async fn list_visible(
    state: &AppState,
    caller: &Caller,
    q: &ListQuery,
) -> Result<Page<Tagged<TokenView>>, ApiError> {
    let store = state.stores().service_token();
    // `scope` picks the panel: the space's tokens (admin) or the caller's own (the default).
    let space = match q.values("scope") {
        Some(s) if s.len() > 1 => {
            return Err(ApiError::BadRequest(
                "scope: tokens are listed for one scope at a time".into(),
            ));
        }
        Some(s) => s.contains("space"),
        None => false,
    };
    let tokens = if space {
        space_admin(caller)?;
        store.list_space().await
    } else {
        store.list_for_owner(caller.id()).await
    }
    .map_err(ApiError::from_store)?;
    let views = tokens.into_iter().map(to_view).collect();
    page_tagged(state, TagKind::Token, q, views, |v| v.id.to_string()).await
}

async fn list(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(raw): RawQuery,
) -> Result<Json<Page<Tagged<TokenView>>>, ApiError> {
    let q = ListQuery::from_raw(&TokenView::SPEC, raw.as_deref())?;
    Ok(Json(list_visible(&state, &caller, &q).await?))
}

async fn revoke(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let store = state.stores().service_token();
    let is_admin = space_admin(&caller).is_ok();
    let record = store
        .get_by_id(id)
        .await
        .map_err(ApiError::from_store)?
        .filter(|r| match r.owner_id {
            Some(owner) => owner == caller.id(),
            None => is_admin,
        })
        .ok_or_else(|| ApiError::NotFound("not found".into()))?;
    store
        .revoke(record.id)
        .await
        .map_err(ApiError::from_store)?;
    Ok(StatusCode::NO_CONTENT)
}
