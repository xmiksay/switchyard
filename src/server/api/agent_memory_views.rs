//! The wire shapes of an agent's memory (issue #65) and which memory a request names: the agent's
//! live files, or a draft layer over them (`?layer=<version id>`, its author's and `admin`'s; only
//! the agent's own pending version or one whose draft runs wrote into the agent's memory; the
//! live files it reads through to only for whoever may read the live memory).

use std::collections::BTreeSet;

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::json;
use uuid::Uuid;

use crate::agent::memory::{MemoryLimits, MemoryRefusal};
use crate::authz::{self, Denied};
use crate::model::{
    DraftLayer, MemoryAuthor, MemoryChange, MemoryChangeKind, MemoryFile, MemoryView, ObjectKind,
    Scope, Slug, VersionStatus,
};
use crate::server::state::AppState;
use crate::versioning::content::Content;

use super::access::ScopeView;
use super::list_page::Listed;
use super::list_query::{Facet, ListSpec, Order};
use super::list_specs_ops::one;
use super::{ApiError, Caller};

/// A refusal of a memory route: the API's own, a person's stale write (`409`, with the version
/// stored now) or a refused file (`422`, with its reason).
#[derive(Debug)]
pub(crate) enum MemoryApiError {
    Api(ApiError),
    Stale { current: Option<i64> },
    Refused(MemoryRefusal),
}

impl From<ApiError> for MemoryApiError {
    fn from(e: ApiError) -> Self {
        Self::Api(e)
    }
}

impl IntoResponse for MemoryApiError {
    fn into_response(self) -> Response {
        match self {
            Self::Api(e) => e.into_response(),
            Self::Stale { current } => (
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "memory_conflict",
                    "message": "the file changed since base_version; read it again",
                    "current_version": current,
                })),
            )
                .into_response(),
            Self::Refused(r) => (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({"error": r.as_str(), "message": r.message()})),
            )
                .into_response(),
        }
    }
}

/// Who wrote a file or a change.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum ByView {
    Run { run_id: Uuid },
    User { user_id: Option<Uuid> },
}

impl From<MemoryAuthor> for ByView {
    fn from(a: MemoryAuthor) -> Self {
        match a {
            MemoryAuthor::Run(run_id) => Self::Run { run_id },
            MemoryAuthor::User(u) => Self::User { user_id: Some(u) },
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct FileView {
    pub file: String,
    pub h1: Option<String>,
    pub version: i64,
    pub bytes: u64,
    pub conflict: bool,
    pub updated_at: DateTime<Utc>,
    pub updated_by: ByView,
    /// Only on a single file's read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
}

impl FileView {
    pub(crate) fn new(f: MemoryFile, with_content: bool) -> Self {
        Self {
            updated_by: match f.updated_by_run {
                Some(run_id) => ByView::Run { run_id },
                None => ByView::User {
                    user_id: f.updated_by_user,
                },
            },
            content: if with_content { f.content } else { None },
            file: f.file,
            h1: f.h1,
            version: f.version,
            bytes: f.bytes,
            conflict: f.conflict,
            updated_at: f.updated_at,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct AckView {
    pub by: Uuid,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ChangeView {
    pub id: i64,
    pub at: DateTime<Utc>,
    pub file: String,
    pub kind: &'static str,
    pub version: i64,
    pub base_version: Option<i64>,
    pub by: ByView,
    pub h1_before: Option<String>,
    pub h1_after: Option<String>,
    pub acknowledged: Option<AckView>,
    /// A draft layer's change: never unread (`MemoryStore::unread_count`'s rule).
    #[serde(skip)]
    pub in_layer: bool,
    /// Only on a single change's read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

impl From<MemoryChange> for ChangeView {
    fn from(c: MemoryChange) -> Self {
        Self {
            id: c.id,
            at: c.at,
            kind: c.kind.as_str(),
            version: c.version,
            base_version: c.base_version,
            by: c.by.into(),
            in_layer: c.layer.is_some(),
            acknowledged: match (c.acknowledged_by, c.acknowledged_at) {
                (Some(by), Some(at)) => Some(AckView { by, at }),
                _ => None,
            },
            file: c.file,
            h1_before: c.h1_before,
            h1_after: c.h1_after,
            before: c.before,
            after: c.after,
        }
    }
}

impl Listed for ChangeView {
    const SPEC: ListSpec = ListSpec {
        tags: false,
        text: true,
        facets: &[
            Facet::of("kind", &MemoryChangeKind::ALL),
            Facet::of("unread", &["true", "false"]),
            Facet::picker("layer"),
        ],
        sorts: &["at", "file"],
        default_sort: "at",
        default_order: Order::Desc,
    };
    fn text(&self) -> Vec<&str> {
        let mut out = vec![self.file.as_str()];
        out.extend(self.h1_before.as_deref());
        out.extend(self.h1_after.as_deref());
        out
    }
    fn facet(&self, key: &str) -> Vec<String> {
        match key {
            "kind" => one(self.kind),
            "unread" => one(if self.acknowledged.is_none() && !self.in_layer {
                "true"
            } else {
                "false"
            }),
            _ => Vec::new(),
        }
    }
    fn sort_key(&self, field: &str) -> String {
        match field {
            "file" => self.file.clone(),
            // Ids grow with time; a time's text form does not sort.
            _ => format!("{:020}", self.id),
        }
    }
    fn id(&self) -> String {
        format!("{:020}", self.id)
    }
}

/// `GET /api/agents/{slug}/memory`.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct MemoryOverview {
    pub agent: String,
    #[serde(flatten)]
    pub scope: ScopeView,
    pub layer: Option<Uuid>,
    pub limits: MemoryLimits,
    pub usage: UsageView,
    pub can_write: bool,
    /// Unread changes of the live memory (a layer's are never unread).
    pub unread: u64,
    /// `MEMORY.md` as a run starting now would get it.
    pub index: String,
    pub files: Vec<FileView>,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub(crate) struct UsageView {
    pub files: u64,
    pub bytes: u64,
}

/// One agent's line of `GET /api/memory/unread`.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct UnreadAgent {
    pub slug: String,
    #[serde(flatten)]
    pub scope: ScopeView,
    pub unread: u64,
    pub conflicts: u64,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct UnreadView {
    pub total: u64,
    pub conflicts: u64,
    pub agents: Vec<UnreadAgent>,
}

/// The memory a request names, once the caller may read it.
pub(crate) struct Resolved {
    pub view: MemoryView,
    pub limits: MemoryLimits,
    /// The agent's scope variables: what a person's write is masked against too.
    pub vars: BTreeSet<String>,
    pub can_write: bool,
    /// A draft layer read by someone who may not read the agent's live memory: only the layer's
    /// own files, never the live ones it reads through to — nor a change's `before` taken from
    /// one (`MemoryChangeQuery::hide_live_before`).
    pub layer_only: bool,
}

impl Resolved {
    /// Whether the caller sees `f` (see [`Self::layer_only`]).
    pub(crate) fn shows(&self, f: &MemoryFile) -> bool {
        !self.layer_only || f.in_layer
    }
}

fn missing(slug: &str) -> ApiError {
    ApiError::NotFound(format!("agent {slug:?} not found"))
}

/// Agent `slug`'s memory — the live one, or the draft layer of pending version `layer`.
pub(crate) async fn resolve(
    state: &AppState,
    caller: &Caller,
    slug: &str,
    layer: Option<Uuid>,
) -> Result<Resolved, ApiError> {
    let parsed: Slug = slug.parse().map_err(|_| missing(slug))?;
    let p = &caller.principal;
    let agents = state.stores().agent();
    let found = agents
        .scope_of(&parsed)
        .await
        .map_err(ApiError::from_store)?;
    // A never-approved space agent has no row, only its draft runs' layers.
    let scope = match (found, layer) {
        (Some(s), _) => s,
        (None, Some(_)) => Scope::Space,
        (None, None) => return Err(missing(slug)),
    };
    let no_layer = |id: Uuid| ApiError::NotFound(format!("draft layer {id} not found"));
    // The live memory takes the agent's read rule; a draft layer its own (its draft's author and
    // admin), whatever claims they hold on the agent.
    let (layer, draft) = match layer {
        None => {
            authz::can_read_agent_memory(p, &scope, &parsed).map_err(|_| missing(slug))?;
            (None, None)
        }
        // The same answer as a layer of a missing slug: the agent's existence is not told.
        Some(id) if !scope.is_space() => return Err(no_layer(id)),
        Some(id) => {
            let version = state
                .stores()
                .version()
                .get(id)
                .await
                .map_err(ApiError::from_store)?
                .filter(|v| v.status == VersionStatus::Pending)
                .ok_or_else(|| no_layer(id))?;
            authz::can_read_memory_layer(p, version.author).map_err(|_| no_layer(id))?;
            let own = version.kind == ObjectKind::Agent && version.slug == parsed;
            // Only a layer the runtime keeps for this agent: its own draft's, or one a draft run
            // of another draft (a script naming the agent) wrote into. Any other pending version
            // would only put its name over the live memory.
            if !own
                && !state
                    .stores()
                    .memory()
                    .holds_layer(&parsed, id)
                    .await
                    .map_err(ApiError::from_store)?
            {
                return Err(no_layer(id));
            }
            // The agent's own draft: its limits and variables are what its draft runs use.
            let draft = match own.then(|| Content::parse(ObjectKind::Agent, &version.content)) {
                Some(Ok(Content::Agent(spec))) => Some(spec),
                _ => None,
            };
            let layer = DraftLayer {
                version: id,
                author: version.author,
            };
            (Some(layer), draft)
        }
    };
    let def = match (found, &draft) {
        (Some(s), None) => agents.get(s, &parsed).await.map_err(ApiError::from_store)?,
        _ => None,
    };
    let spec = draft.or(def.map(|d| d.spec));
    let (limits, vars) = spec.map_or_else(Default::default, |s| (s.memory_limits(), s.vars));
    // A layer reads through to the live files; that underlay takes the live memory's own rule.
    let layer_only = layer.is_some() && authz::can_read_agent_memory(p, &scope, &parsed).is_err();
    Ok(Resolved {
        layer_only,
        can_write: layer.is_none() && authz::can_write_agent_memory(p, &scope, &parsed).is_ok(),
        view: MemoryView {
            scope,
            agent: parsed,
            layer,
        },
        limits,
        vars,
    })
}

impl Resolved {
    /// `404` / `403` as `authz::can_write_agent_memory` says; a layer is never written by hand.
    pub(crate) fn check_writable(&self, caller: &Caller) -> Result<(), ApiError> {
        if self.view.layer.is_some() {
            return Err(ApiError::BadRequest(
                "a draft layer is written by its draft runs only".into(),
            ));
        }
        let v = &self.view;
        authz::can_write_agent_memory(&caller.principal, &v.scope, &v.agent).map_err(|d| match d {
            Denied::NotFound => missing(v.agent.as_str()),
            Denied::Forbidden => ApiError::Forbidden(
                "changing an agent's memory takes agent.<slug>.write or admin".into(),
            ),
        })
    }
}
