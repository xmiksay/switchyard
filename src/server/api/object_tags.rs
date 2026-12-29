//! Which tags an object carries (issue #53): `PUT /api/object_tags/{kind}/{key}` with
//! `{"tags": [slug, …]}` replaces them and answers `{"tags": [...]}` — what it carries now. The
//! one way to tag anything: a definition's own create/update ignores `tags`, and a retag is no
//! draft — it applies at once, even on a space object. A slug the store does not hold is
//! dropped silently.
//!
//! The key is the object's slug (unique per kind across every scope), a runner's or a token's
//! id. The object must be one the caller can read (else `404`, exactly like a missing one), and
//! `authz::can_tag` decides the write — that kind's own write rule.
//!
//! Every list and get of a taggable kind answers its rows as [`Tagged`]: the view plus `tags`,
//! read from the rows the caller already sees — never a listing across objects it cannot.

use std::collections::BTreeSet;

use axum::extract::{Path, State};
use axum::routing::put;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::authz::{self, Denied, TagRule};
use crate::model::{Scope, TagKind};
use crate::server::state::AppState;

use super::access::{self, Kind};
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new().route("/object_tags/{kind}/{key}", put(assign))
}

/// A list or get row of a taggable kind: its view and the tag slugs it carries (sorted).
#[derive(Debug, Clone, Serialize)]
pub struct Tagged<V> {
    #[serde(flatten)]
    pub view: V,
    pub tags: Vec<String>,
}

/// Every view of `kind` with its tags; `key` names the object a view shows.
pub(crate) async fn tag_all<V>(
    state: &AppState,
    kind: TagKind,
    views: Vec<V>,
    key: impl Fn(&V) -> String,
) -> Result<Vec<Tagged<V>>, ApiError> {
    let mut by_key = state
        .stores()
        .tag()
        .of_kind(kind)
        .await
        .map_err(ApiError::from_store)?;
    Ok(views
        .into_iter()
        .map(|view| {
            let tags = by_key.remove(&key(&view)).unwrap_or_default();
            Tagged { view, tags }
        })
        .collect())
}

/// One view of `kind` with its tags.
pub(crate) async fn tag_one<V>(
    state: &AppState,
    kind: TagKind,
    view: V,
    key: &str,
) -> Result<Tagged<V>, ApiError> {
    let tags = state
        .stores()
        .tag()
        .of_object(kind, key)
        .await
        .map_err(ApiError::from_store)?;
    Ok(Tagged { view, tags })
}

#[derive(Debug, Clone, Deserialize)]
pub struct AssignBody {
    pub tags: BTreeSet<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Assigned {
    pub tags: Vec<String>,
}

fn not_found(kind: TagKind, key: &str) -> ApiError {
    ApiError::NotFound(format!("{kind} {key:?} not found"))
}

/// The definition kinds `access` already resolves (drafts of space objects included).
fn access_kind(kind: TagKind) -> Option<Kind> {
    Some(match kind {
        TagKind::Service => Kind::Service,
        TagKind::ApiCall => Kind::ApiCall,
        TagKind::Instance => Kind::Instance,
        TagKind::Authorization => Kind::Authorization,
        TagKind::ExternalApp => Kind::ExternalApp,
        TagKind::Script => Kind::Script,
        TagKind::Command => Kind::Command,
        TagKind::Agent => Kind::Agent,
        TagKind::Skill => Kind::Skill,
        TagKind::Endpoint => Kind::Endpoint,
        TagKind::Hook | TagKind::Schedule | TagKind::Runner | TagKind::Token => return None,
    })
}

/// The scope of the object `(kind, key)`, if `caller` may read it; `404` otherwise.
async fn readable_scope(
    state: &AppState,
    caller: &Caller,
    kind: TagKind,
    key: &str,
) -> Result<Scope, ApiError> {
    if let Some(k) = access_kind(kind) {
        return access::readable(state, caller, k, key).await;
    }
    let missing = || not_found(kind, key);
    match kind {
        TagKind::Hook => super::hooks::readable(state, caller, key)
            .await
            .map(|_| Scope::Space),
        TagKind::Schedule => super::schedules::readable(state, caller, key)
            .await
            .map(|_| Scope::Space),
        TagKind::Runner => {
            let id: Uuid = key.parse().map_err(|_| missing())?;
            let runner = state
                .stores()
                .runner()
                .get(id)
                .await
                .map_err(ApiError::from_store)?
                .ok_or_else(missing)?;
            authz::can_read_runner(&caller.principal, &runner.scope).map_err(|_| missing())?;
            Ok(runner.scope)
        }
        // A token is read only by its owner, a space token only by `admin` (`api::tokens`).
        _ => {
            let id: Uuid = key.parse().map_err(|_| missing())?;
            let token = state
                .stores()
                .service_token()
                .get_by_id(id)
                .await
                .map_err(ApiError::from_store)?
                .ok_or_else(missing)?;
            let scope = Scope::from_owner(token.owner_id);
            let readable = match scope {
                Scope::Space => caller.principal.is_admin(),
                Scope::User(owner) => caller.principal.user_id() == Some(owner),
            };
            if readable { Ok(scope) } else { Err(missing()) }
        }
    }
}

/// Replaces the tags of `(kind, key)` — shared with the MCP control plane's `tag.assign`.
pub(crate) async fn assign_as(
    state: &AppState,
    caller: &Caller,
    kind: TagKind,
    key: &str,
    wanted: &BTreeSet<String>,
) -> Result<Assigned, ApiError> {
    let scope = readable_scope(state, caller, kind, key).await?;
    let rule = TagRule::of(kind, state.cfg.runners.personal);
    authz::can_tag(&caller.principal, rule, &scope).map_err(|d| match d {
        Denied::NotFound => not_found(kind, key),
        Denied::Forbidden => ApiError::Forbidden(match rule {
            TagRule::Definition => format!("tagging a space {kind} takes editor or admin"),
            _ => format!("tagging a space {kind} takes admin"),
        }),
    })?;
    let tags = state
        .stores()
        .tag()
        .assign(kind, key, wanted)
        .await
        .map_err(ApiError::from_store)?;
    Ok(Assigned { tags })
}

async fn assign(
    State(state): State<AppState>,
    caller: Caller,
    Path((kind, key)): Path<(String, String)>,
    Json(body): Json<AssignBody>,
) -> Result<Json<Assigned>, ApiError> {
    let kind: TagKind = kind.parse().map_err(ApiError::BadRequest)?;
    Ok(Json(
        assign_as(&state, &caller, kind, &key, &body.tags).await?,
    ))
}
