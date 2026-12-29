//! The space side of every definition route (roadmap 2c): a space object is read from its
//! versions and written only as a pending version (`versioning::propose`). Personal objects keep
//! going straight to their stores.
//!
//! A space view shows what the object is about to become — the pending version, unless that is a
//! tombstone — and carries `pending` describing the draft, so a form always edits the pending
//! version (approvals.md). The approved content is in the change set's diff and the history.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::Serialize;
use uuid::Uuid;

use crate::model::{ObjectKind, Slug, VersionRecord};
use crate::server::state::AppState;
use crate::versioning::content::{Content, ServiceContent, same_content};
use crate::versioning::{self, DraftChange, DraftError, ObjectVersions};

use super::{ApiError, Caller};

/// What is pending on a space object.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DraftView {
    pub version_id: Uuid,
    /// `new` | `modified` | `deleted` | `repinned` (only a dependency moved).
    pub state: &'static str,
    pub author: Option<Uuid>,
    pub updated_at: DateTime<Utc>,
}

pub(crate) fn draft_view(o: &ObjectVersions) -> Option<DraftView> {
    let p = o.pending.as_ref()?;
    let state = match &o.approved {
        _ if p.deleted => "deleted",
        None => "new",
        Some(a) if same_content(a.kind, &a.content, &p.content) => "repinned",
        Some(_) => "modified",
    };
    Some(DraftView {
        version_id: p.id,
        state,
        author: p.author,
        updated_at: p.updated_at,
    })
}

/// The version a space view shows: the pending one unless it deletes the object.
pub(crate) fn shown(o: &ObjectVersions) -> Option<&VersionRecord> {
    match &o.pending {
        Some(p) if !p.deleted => Some(p),
        _ => o.approved.as_ref(),
    }
}

pub(crate) fn shown_content(o: &ObjectVersions) -> Result<Option<Content>, ApiError> {
    shown(o)
        .map(|v| Content::parse(v.kind, &v.content))
        .transpose()
        .map_err(|_| ApiError::Internal)
}

pub(crate) fn draft_err(e: DraftError) -> ApiError {
    match e {
        DraftError::NotFound(kind, slug) => {
            ApiError::NotFound(format!("{kind} {slug:?} not found"))
        }
        DraftError::Conflict(m) => ApiError::BadRequest(m),
        DraftError::Invalid(errors) => ApiError::Validation(errors),
        DraftError::Content(c) => ApiError::BadRequest(c.to_string()),
        DraftError::Store(s) => ApiError::from_store(s),
    }
}

/// Proposes `changes` as `caller` (the version's author) — and, when the session asked
/// `?apply=true` without four eyes, approves them in the same transaction (Fáze H).
pub(crate) async fn propose(
    state: &AppState,
    caller: &Caller,
    changes: Vec<DraftChange>,
) -> Result<Vec<VersionRecord>, ApiError> {
    if !caller.apply {
        return versioning::propose(&state.stores(), caller.principal.user_id(), changes)
            .await
            .map_err(draft_err);
    }
    let who =
        crate::authz::can_apply(&caller.principal, state.cfg.approval_four_eyes).map_err(|_| {
            ApiError::Forbidden(
                "saving and approving at once takes approver or admin, with four eyes off".into(),
            )
        })?;
    let out = versioning::propose_and_apply(&state.stores(), &who, changes)
        .await
        .map_err(|e| match e {
            // With `apply` the draft's set check is the approval's: an invalid set is `422`, as
            // on `/api/changes/{id}/approve`.
            versioning::ApplyError::Draft(DraftError::Invalid(errors)) => {
                ApiError::Unprocessable(errors)
            }
            versioning::ApplyError::Draft(d) => draft_err(d),
            versioning::ApplyError::OtherAuthors => ApiError::Conflict(e.to_string()),
            versioning::ApplyError::Decide(d) => super::changes::decide_err(d),
        })?;
    after_approval(state);
    Ok(out)
}

/// What follows every approval: a switched authorization or app must not keep serving tokens
/// minted under the old one.
pub(crate) fn after_approval(state: &AppState) {
    state.tokens.clear();
}

pub(crate) async fn object(
    state: &AppState,
    kind: ObjectKind,
    slug: &Slug,
) -> Result<ObjectVersions, ApiError> {
    versioning::object(&state.stores(), kind, slug)
        .await
        .map_err(ApiError::from_store)
}

pub(crate) async fn objects(
    state: &AppState,
    kind: ObjectKind,
) -> Result<BTreeMap<Slug, ObjectVersions>, ApiError> {
    versioning::objects(&state.stores(), kind)
        .await
        .map_err(ApiError::from_store)
}

/// A space object that must exist (as shown) for an update or delete.
pub(crate) async fn existing(
    state: &AppState,
    kind: ObjectKind,
    slug: &Slug,
) -> Result<(ObjectVersions, Content), ApiError> {
    let o = object(state, kind, slug).await?;
    match (shown_content(&o)?, &o.pending) {
        (Some(c), p) if !p.as_ref().is_some_and(|p| p.deleted) => Ok((o, c)),
        _ => Err(ApiError::NotFound(format!(
            "{kind} {:?} not found",
            slug.as_str()
        ))),
    }
}

/// A space slug a create must not reuse: the object exists, approved or as a draft.
pub(crate) async fn ensure_new(
    state: &AppState,
    kind: ObjectKind,
    slug: &Slug,
) -> Result<(), ApiError> {
    let o = object(state, kind, slug).await?;
    if o.approved.is_some() || o.pending.is_some() {
        return Err(ApiError::BadRequest(format!(
            "{kind} {:?} already exists",
            slug.as_str()
        )));
    }
    Ok(())
}

/// The space service (shown content) that has api_call `slug`, if any.
pub(crate) async fn service_of_api_call(
    state: &AppState,
    slug: &str,
) -> Result<Option<(Slug, ObjectVersions, ServiceContent)>, ApiError> {
    for (service, o) in objects(state, ObjectKind::Service).await? {
        if let Some(Content::Service(c)) = shown_content(&o)?
            && c.api_calls.contains_key(slug)
        {
            return Ok(Some((service, o, c)));
        }
    }
    Ok(None)
}

/// Whether a space object `slug` exists only as a draft (no live row yet).
pub(crate) async fn drafted(
    state: &AppState,
    kind: ObjectKind,
    slug: &Slug,
) -> Result<bool, ApiError> {
    Ok(object(state, kind, slug).await?.pending.is_some())
}
