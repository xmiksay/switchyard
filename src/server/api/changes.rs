//! `GET /api/changes[/{version_id}]`, `POST /api/changes/{version_id}/{approve,reject,discard}`
//! and `GET /api/versions/{kind}/{slug}` — the approval screen (roadmap 2c).
//!
//! Session only, like every `/api/*` route — **and this is the only place a change set is
//! decided**: no MCP tool, token or CLI command approves (design §2). Every `member` reads the
//! drafts (R2c/T12); `approver`/`admin` approve or reject, by the set hash the UI showed (a moved set
//! is `409`); an `editor` discards. A set that would not validate once switched is `422` and
//! nothing is written. `SY_APPROVAL_FOUR_EYES` keeps every author of a set from approving it.

use std::collections::BTreeMap;

use axum::extract::{Path, RawQuery, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::authz::{self, Denied};
use crate::model::{Decision, ObjectKind, Scope, Slug, VersionRecord};
use crate::server::state::AppState;
use crate::versioning::{self, ChangeKind, ChangeSet, DecideError};

use super::list_page::{Listed, apply};
use super::list_query::{ListQuery, Page};
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/changes", get(list))
        .route("/changes/{version_id}", get(detail))
        .route("/changes/{version_id}/{decision}", post(decide))
        .route("/versions/{kind}/{slug}", get(history))
}

#[derive(Debug, Serialize)]
pub(crate) struct EntryView {
    pub(crate) kind: ObjectKind,
    pub(crate) slug: String,
    pub(crate) version_id: Uuid,
    pub(crate) approved_version_id: Option<Uuid>,
    pub(crate) hash: String,
    pub(crate) change: ChangeKind,
    pub(crate) author: Option<Uuid>,
    pub(crate) updated_at: DateTime<Utc>,
    /// Detail only: the approved and the pending content (never a secret).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) approved: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) pending: Option<Value>,
    /// The plugin the version came from (Fáze 5): the approver sees its label.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) plugin: Option<PluginTag>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct PluginTag {
    pub(crate) slug: String,
    pub(crate) version: String,
}

type Plugins = BTreeMap<Uuid, PluginTag>;

async fn plugins(state: &AppState) -> Result<Plugins, ApiError> {
    Ok(state
        .stores()
        .plugin()
        .list()
        .await
        .map_err(ApiError::from_store)?
        .into_iter()
        .map(|p| {
            (
                p.id,
                PluginTag {
                    slug: p.slug.as_str().to_owned(),
                    version: p.version,
                },
            )
        })
        .collect())
}

#[derive(Debug, Serialize)]
pub(crate) struct SetView {
    pub(crate) set_hash: String,
    pub(crate) entries: Vec<EntryView>,
}

#[derive(Debug, Serialize)]
struct ToolsView {
    endpoint: String,
    /// The approved endpoint's tools; `None` for a new endpoint.
    before: Option<Vec<String>>,
    /// The tools once the set is approved; `error` when it would not plan.
    after: Vec<String>,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct DetailView {
    #[serde(flatten)]
    set: SetView,
    tools: Vec<ToolsView>,
    /// Whether the set as a whole materializes; the reason when it does not.
    error: Option<String>,
    four_eyes: bool,
}

fn entry_view(e: &versioning::ChangeEntry, with_content: bool, plugins: &Plugins) -> EntryView {
    EntryView {
        kind: e.pending.kind,
        slug: e.pending.slug.as_str().to_owned(),
        version_id: e.pending.id,
        approved_version_id: e.approved.as_ref().map(|a| a.id),
        hash: e.pending.hash.clone(),
        change: e.change,
        author: e.pending.author,
        updated_at: e.pending.updated_at,
        approved: with_content
            .then(|| e.approved.as_ref().map(|a| a.content.clone()))
            .flatten(),
        pending: (with_content && !e.pending.deleted).then(|| e.pending.content.clone()),
        plugin: e.pending.plugin.and_then(|id| plugins.get(&id).cloned()),
    }
}

fn set_view(set: &ChangeSet, with_content: bool, plugins: &Plugins) -> SetView {
    SetView {
        set_hash: set.hash.clone(),
        entries: set
            .entries
            .iter()
            .map(|e| entry_view(e, with_content, plugins))
            .collect(),
    }
}

fn ensure_member(caller: &Caller) -> Result<(), ApiError> {
    if authz::can_read(&caller.principal, &Scope::Space) {
        Ok(())
    } else {
        Err(ApiError::NotFound("not found".into()))
    }
}

async fn list(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(raw): RawQuery,
) -> Result<Json<Page<SetView>>, ApiError> {
    let q = ListQuery::from_raw(&SetView::SPEC, raw.as_deref())?;
    Ok(Json(list_as(&state, &caller, &q).await?))
}

/// The pending change sets under the list contract: every member reads them.
pub(super) async fn list_as(
    state: &AppState,
    caller: &Caller,
    q: &ListQuery,
) -> Result<Page<SetView>, ApiError> {
    ensure_member(caller)?;
    let sets = versioning::change_sets(&state.stores())
        .await
        .map_err(ApiError::from_store)?;
    let plugins = plugins(state).await?;
    let views = sets.iter().map(|s| set_view(s, false, &plugins)).collect();
    Ok(apply(q, views))
}

async fn load(state: &AppState, version_id: Uuid) -> Result<ChangeSet, ApiError> {
    versioning::load_set(&state.stores(), version_id)
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(|| ApiError::NotFound("no open change set holds that version".into()))
}

fn tool_names(plan: &crate::resolve::EndpointPlan) -> Vec<String> {
    let mut names: Vec<String> = plan.tools.iter().map(|t| t.name.clone()).collect();
    names.sort();
    names
}

async fn detail(
    State(state): State<AppState>,
    caller: Caller,
    Path(version_id): Path<Uuid>,
) -> Result<Json<DetailView>, ApiError> {
    ensure_member(&caller)?;
    let set = load(&state, version_id).await?;
    let stores = state.stores();
    let endpoints: Vec<(Slug, bool)> = set
        .entries
        .iter()
        .filter(|e| e.pending.kind == ObjectKind::Endpoint)
        .map(|e| (e.pending.slug.clone(), e.pending.deleted))
        .collect();
    let alive: Vec<Slug> = endpoints
        .iter()
        .filter(|(_, deleted)| !deleted)
        .map(|(s, _)| s.clone())
        .collect();
    let versions: Vec<VersionRecord> = set.entries.iter().map(|e| e.pending.clone()).collect();
    let after = versioning::draft_plans(&stores, &versions, &alive)
        .await
        .map_err(ApiError::from_store)?;
    let mut tools = Vec::new();
    let error = after.as_ref().err().cloned();
    for (slug, deleted) in &endpoints {
        let before = match stores.endpoint().scope_of(slug).await {
            Ok(Some(Scope::Space)) => state
                .plans
                .get_or_build(&stores, Scope::Space, slug)
                .await
                .ok()
                .map(|p| tool_names(&p)),
            _ => None,
        };
        let (after_names, err) = match (&after, deleted) {
            (_, true) => (Vec::new(), None),
            (Ok(plans), false) => match plans.get(slug) {
                Some(Ok(p)) => (tool_names(p), None),
                Some(Err(e)) => (Vec::new(), Some(e.clone())),
                None => (Vec::new(), None),
            },
            (Err(e), false) => (Vec::new(), Some(e.clone())),
        };
        tools.push(ToolsView {
            endpoint: slug.as_str().to_owned(),
            before,
            after: after_names,
            error: err,
        });
    }
    Ok(Json(DetailView {
        set: set_view(&set, true, &plugins(&state).await?),
        tools,
        error,
        four_eyes: state.cfg.approval_four_eyes,
    }))
}

#[derive(Debug, Deserialize)]
struct DecideBody {
    set_hash: String,
}

#[derive(Debug, Serialize)]
struct DecidedView {
    change_set_id: Uuid,
    decision: Decision,
}

fn forbidden(d: Denied, what: &str) -> ApiError {
    match d {
        Denied::NotFound => ApiError::NotFound("not found".into()),
        Denied::Forbidden => ApiError::Forbidden(format!(
            "{what} a change set takes {}",
            match what {
                "discarding" => "editor, approver or admin",
                _ => "approver or admin",
            }
        )),
    }
}

pub(super) fn decide_err(e: DecideError) -> ApiError {
    match e {
        DecideError::NotFound => ApiError::NotFound(e.to_string()),
        DecideError::Stale => ApiError::Conflict(e.to_string()),
        DecideError::FourEyes => ApiError::Forbidden(e.to_string()),
        DecideError::Invalid(errors) => ApiError::Unprocessable(errors),
        DecideError::Store(s) => ApiError::from_store(s),
    }
}

async fn decide(
    State(state): State<AppState>,
    caller: Caller,
    Path((version_id, decision)): Path<(Uuid, String)>,
    Json(body): Json<DecideBody>,
) -> Result<Json<DecidedView>, ApiError> {
    let stores = state.stores();
    let (id, decision) = match decision.as_str() {
        "approve" => {
            let who =
                authz::can_approve(&caller.principal).map_err(|d| forbidden(d, "approving"))?;
            let four_eyes = state.cfg.approval_four_eyes;
            let id = versioning::approve(&stores, &who, version_id, &body.set_hash, four_eyes)
                .await
                .map_err(decide_err)?;
            (id, Decision::Approved)
        }
        "reject" => {
            let who =
                authz::can_approve(&caller.principal).map_err(|d| forbidden(d, "rejecting"))?;
            let id = versioning::reject(&stores, &who, version_id, &body.set_hash)
                .await
                .map_err(decide_err)?;
            (id, Decision::Rejected)
        }
        "discard" => {
            let who =
                authz::can_discard(&caller.principal).map_err(|d| forbidden(d, "discarding"))?;
            let id = versioning::discard(&stores, who, version_id, &body.set_hash)
                .await
                .map_err(decide_err)?;
            (id, Decision::Discarded)
        }
        other => return Err(ApiError::NotFound(format!("no decision {other:?}"))),
    };
    if decision == Decision::Approved {
        super::drafts::after_approval(&state);
    }
    Ok(Json(DecidedView {
        change_set_id: id,
        decision,
    }))
}

#[derive(Debug, Serialize)]
struct HistoryView {
    version_id: Uuid,
    status: crate::model::VersionStatus,
    deleted: bool,
    hash: String,
    author: Option<Uuid>,
    change_set_id: Option<Uuid>,
    /// Its author saved and approved it at once, without review (Fáze H).
    applied_directly: bool,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    content: Value,
}

async fn history(
    State(state): State<AppState>,
    caller: Caller,
    Path((kind, slug)): Path<(String, String)>,
) -> Result<Json<Vec<HistoryView>>, ApiError> {
    ensure_member(&caller)?;
    let kind: ObjectKind = kind.parse().map_err(ApiError::NotFound)?;
    let slug: Slug = slug
        .parse()
        .map_err(|_| ApiError::NotFound("not found".into()))?;
    let stores = state.stores();
    let versions = stores
        .version()
        .history(kind, &slug)
        .await
        .map_err(ApiError::from_store)?;
    let sets: Vec<Uuid> = versions.iter().filter_map(|v| v.change_set).collect();
    let direct = stores
        .version()
        .applied_directly(&sets)
        .await
        .map_err(ApiError::from_store)?;
    Ok(Json(
        versions
            .into_iter()
            .map(|v| HistoryView {
                version_id: v.id,
                status: v.status,
                deleted: v.deleted,
                hash: v.hash,
                author: v.author,
                change_set_id: v.change_set,
                applied_directly: v.change_set.is_some_and(|id| direct.contains(&id)),
                created_at: v.created_at,
                updated_at: v.updated_at,
                content: v.content,
            })
            .collect(),
    ))
}
