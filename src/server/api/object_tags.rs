//! Which tags an object carries (issue #53): `PUT /api/object_tags/{kind}/{key}` with
//! `{"tags": [slug, …]}` replaces them and answers `{"tags": [...]}` — what it carries now. The
//! one way to tag anything: a definition's own create/update ignores `tags`, and a retag is no
//! draft — it applies at once, even on a space object. A slug the store does not hold is
//! dropped silently.
//!
//! The key is the object's slug (unique per kind across every scope), a runner's or a token's
//! id, a plugin's name or a variable's `space:NAME` / `personal:NAME` — resolved to the stored
//! key by [`super::object_tags_key`]. The object must be one the caller can read (else `404`,
//! exactly like a missing one), and `authz::can_tag` decides the write — that kind's own write
//! rule.
//!
//! Every list and get of a taggable kind answers its rows as [`Tagged`]: the view plus `tags`,
//! read from the rows the caller already sees — never a listing across objects it cannot.

use std::collections::BTreeSet;

use crate::authz::{self, Denied, TagRule};
use crate::model::TagKind;
use crate::server::state::AppState;
use axum::extract::{Path, State};
use axum::routing::put;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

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
    let keyed = views.into_iter().map(|v| (key(&v), v)).collect();
    tag_keyed(state, kind, keyed).await
}

/// [`tag_all`] for views that do not carry their own key (a variable's names its owner).
pub(crate) async fn tag_keyed<V>(
    state: &AppState,
    kind: TagKind,
    keyed: Vec<(String, V)>,
) -> Result<Vec<Tagged<V>>, ApiError> {
    let keys = keyed.iter().map(|(k, _)| k.clone()).collect();
    let mut by_key = state
        .stores()
        .tag()
        .of_keys(kind, keys)
        .await
        .map_err(ApiError::from_store)?;
    Ok(keyed
        .into_iter()
        .map(|(key, view)| Tagged {
            view,
            tags: by_key.remove(&key).unwrap_or_default(),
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

/// Replaces the tags of `(kind, key)` — shared with the MCP control plane's `tag.assign`.
pub(crate) async fn assign_as(
    state: &AppState,
    caller: &Caller,
    kind: TagKind,
    key: &str,
    wanted: &BTreeSet<String>,
) -> Result<Assigned, ApiError> {
    let (scope, stored) = super::object_tags_key::resolve(state, caller, kind, key).await?;
    let rule = TagRule::of(kind, state.cfg.runners.personal);
    authz::can_tag(&caller.principal, rule, &scope).map_err(|d| match d {
        Denied::NotFound => super::object_tags_key::not_found(kind, key),
        Denied::Forbidden => ApiError::Forbidden(match rule {
            TagRule::Definition => format!("tagging a space {kind} takes editor or admin"),
            _ => format!("tagging a space {kind} takes admin"),
        }),
    })?;
    let tags = state
        .stores()
        .tag()
        .assign(kind, &stored, wanted)
        .await
        .map_err(|e| match e {
            // Deleted since `resolve` saw it: nothing was written.
            crate::store::StoreError::NotFound => super::object_tags_key::not_found(kind, key),
            other => ApiError::from_store(other),
        })?;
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
