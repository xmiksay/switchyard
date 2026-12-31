//! An agent's memory over the SPA's session routes (issue #65). Not in `/api/v1`.
//!
//! | Method | Path | |
//! |---|---|---|
//! | `GET` | `/api/agents/{slug}/memory` | overview: limits, usage, unread, the index, the files (`?layer=`) |
//! | `GET` | `/api/agents/{slug}/memory/files/{file}` | one file with its content (`?layer=`) |
//! | `PUT` | `/api/agents/{slug}/memory/files/{file}` | `{content, base_version}` (`null`/absent: create) |
//! | `DELETE` | `/api/agents/{slug}/memory/files/{file}` | `?base_version=N` (required) → `204` |
//! | `GET` | `/api/agents/{slug}/memory/changes` | the change log, a #64 list (`kind`, `unread`, `layer`) |
//! | `GET` | `/api/agents/{slug}/memory/changes/{id}` | one change with `before` and `after` (`?layer=`) |
//! | `POST` | `/api/agents/{slug}/memory/changes/ack` | `{ids: [..]}` or `{through_id}` → `{acknowledged}` |
//! | `GET` | `/api/memory/unread` | every agent the caller may write with unread changes or conflicts |
//!
//! Reading takes `admin`, `agent.<slug>.read` or `.write` (a personal agent: its owner);
//! writing and acknowledging `admin` or `agent.<slug>.write` (`authz::can_read_agent_memory`,
//! `can_write_agent_memory`); a draft layer is its author's and `admin`'s, and read-only. A
//! person's write never merges: a stale `base_version` is `409 {error: "memory_conflict",
//! current_version}`; a refused file `422 {error: <reason>, message}`. It is masked against the
//! agent's scope variables, clears the file's conflict flag and is logged read by its writer.

use axum::extract::{Path, Query, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::agent::memory::render;
use crate::authz;
use crate::model::{MemoryAckScope, MemoryAuthor, MemoryEdit, MemoryWrite, MemoryWriteOutcome};
use crate::server::state::AppState;

use super::agent_memory_views::{
    ChangeView, FileView, MemoryApiError, MemoryOverview, Resolved, UnreadAgent, UnreadView,
    UsageView, resolve,
};
use super::list_page::{Listed, apply};
use super::list_query::{ListQuery, Page};
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/agents/{slug}/memory", get(overview))
        .route(
            "/agents/{slug}/memory/files/{file}",
            get(get_file).put(put_file).delete(delete_file),
        )
        .route("/agents/{slug}/memory/changes", get(changes))
        .route("/agents/{slug}/memory/changes/ack", post(ack))
        .route("/agents/{slug}/memory/changes/{id}", get(change))
        .route("/memory/unread", get(unread))
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LayerQuery {
    pub layer: Option<Uuid>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteQuery {
    /// Required; checked after the agent is resolved, so someone else's answers `404`.
    #[serde(default)]
    base_version: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PutBody {
    content: String,
    #[serde(default)]
    base_version: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AckBody {
    #[serde(default)]
    ids: Option<Vec<i64>>,
    #[serde(default)]
    through_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NoParams {}

fn file_missing(file: &str) -> ApiError {
    ApiError::NotFound(format!("memory file {file:?} not found"))
}

/// The overview of agent `slug`'s memory (the MCP control plane's `agent.memory.list`).
pub(crate) async fn overview_as(
    state: &AppState,
    caller: &Caller,
    slug: &str,
    layer: Option<Uuid>,
) -> Result<MemoryOverview, ApiError> {
    let r = resolve(state, caller, slug, layer).await?;
    let (index, files) = overview_files(state, &r.view)
        .await
        .map_err(ApiError::from_store)?;
    let unread = state
        .stores()
        .memory()
        .unread_count(&r.view)
        .await
        .map_err(ApiError::from_store)?;
    let usage = UsageView {
        files: files.len() as u64,
        bytes: files.iter().map(|f| f.bytes).sum(),
    };
    Ok(MemoryOverview {
        agent: r.view.agent.as_str().to_owned(),
        scope: r.view.scope.into(),
        layer: r.view.layer_id(),
        limits: r.limits,
        usage,
        can_write: r.can_write,
        unread,
        index,
        files: files.into_iter().map(|f| FileView::new(f, false)).collect(),
    })
}

/// One file with its content (the MCP control plane's `agent.memory.get`).
pub(crate) async fn file_as(
    state: &AppState,
    caller: &Caller,
    slug: &str,
    file: &str,
    layer: Option<Uuid>,
) -> Result<FileView, ApiError> {
    let r = resolve(state, caller, slug, layer).await?;
    read_file(state, &r, file).await
}

async fn read_file(state: &AppState, r: &Resolved, file: &str) -> Result<FileView, ApiError> {
    let f = state
        .stores()
        .memory()
        .get(&r.view, file)
        .await
        .map_err(ApiError::from_store)?
        .filter(|f| !f.deleted())
        .ok_or_else(|| file_missing(file))?;
    Ok(FileView::new(f, true))
}

/// The view's files without tombstones and the index over them.
pub(super) async fn overview_files(
    state: &AppState,
    view: &crate::model::MemoryView,
) -> Result<(String, Vec<crate::model::MemoryFile>), crate::store::StoreError> {
    let files = state.stores().memory().list(view, false).await?;
    let entries: Vec<render::IndexEntry> = files
        .iter()
        .map(|f| render::IndexEntry {
            file: f.file.clone(),
            h1: f.h1.clone().unwrap_or_default(),
            updated_at: f.updated_at,
            conflict: f.conflict,
        })
        .collect();
    Ok((render::index(&entries), files))
}

async fn overview(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Query(q): Query<LayerQuery>,
) -> Result<Json<MemoryOverview>, ApiError> {
    Ok(Json(overview_as(&state, &caller, &slug, q.layer).await?))
}

async fn get_file(
    State(state): State<AppState>,
    caller: Caller,
    Path((slug, file)): Path<(String, String)>,
    Query(q): Query<LayerQuery>,
) -> Result<Json<FileView>, ApiError> {
    Ok(Json(file_as(&state, &caller, &slug, &file, q.layer).await?))
}

/// A person's write of `file`: masked against the agent's scope variables.
async fn write(
    state: &AppState,
    caller: &Caller,
    slug: &str,
    file: &str,
    base: Option<i64>,
    edit: MemoryEdit,
) -> Result<(Resolved, MemoryWriteOutcome), MemoryApiError> {
    let r = resolve(state, caller, slug, None).await?;
    r.check_writable(caller)?;
    let user = caller
        .principal
        .user_id()
        .ok_or_else(|| ApiError::Forbidden("a memory is changed by a person".into()))?;
    let secrets: Vec<Vec<u8>> = state
        .stores()
        .var()
        .values(r.view.scope, &r.vars)
        .await
        .map_err(ApiError::from_store)?
        .values()
        .map(|v| v.expose_for_process().as_bytes().to_vec())
        .collect();
    let w = MemoryWrite {
        file: file.to_owned(),
        base,
        edit,
        by: MemoryAuthor::User(user),
    };
    let out = state
        .stores()
        .memory()
        .apply(&r.view, &w, r.limits, &secrets)
        .await
        .map_err(ApiError::from_store)?;
    match out {
        MemoryWriteOutcome::Refused(reason) => Err(MemoryApiError::Refused(reason)),
        MemoryWriteOutcome::Stale { current } => Err(MemoryApiError::Stale { current }),
        MemoryWriteOutcome::Missing => Err(file_missing(file).into()),
        out => Ok((r, out)),
    }
}

async fn put_file(
    State(state): State<AppState>,
    caller: Caller,
    Path((slug, file)): Path<(String, String)>,
    Query(q): Query<LayerQuery>,
    Json(body): Json<PutBody>,
) -> Result<Json<FileView>, MemoryApiError> {
    if q.layer.is_some() {
        return Err(
            ApiError::BadRequest("a draft layer is written by its draft runs only".into()).into(),
        );
    }
    let edit = MemoryEdit::Put(body.content);
    let (r, _) = write(&state, &caller, &slug, &file, body.base_version, edit).await?;
    Ok(Json(read_file(&state, &r, &file).await?))
}

async fn delete_file(
    State(state): State<AppState>,
    caller: Caller,
    Path((slug, file)): Path<(String, String)>,
    Query(q): Query<DeleteQuery>,
) -> Result<StatusCode, MemoryApiError> {
    let Some(base) = q.base_version else {
        resolve(&state, &caller, &slug, None)
            .await?
            .check_writable(&caller)?;
        return Err(ApiError::BadRequest("base_version is required".into()).into());
    };
    write(
        &state,
        &caller,
        &slug,
        &file,
        Some(base),
        MemoryEdit::Delete,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The change log under the list contract; `layer` picks a draft layer's.
pub(crate) async fn changes_as(
    state: &AppState,
    caller: &Caller,
    slug: &str,
    q: &ListQuery,
) -> Result<Page<ChangeView>, ApiError> {
    let mut q = q.clone();
    let chosen = q.facets.remove("layer").unwrap_or_default();
    if chosen.len() > 1 {
        return Err(ApiError::BadRequest("layer: name one layer".into()));
    }
    let layer = match chosen.first() {
        None => None,
        Some(one) => Some(
            one.parse::<Uuid>()
                .map_err(|_| ApiError::BadRequest(format!("layer {one:?}: a version id")))?,
        ),
    };
    let r = resolve(state, caller, slug, layer).await?;
    let rows = state
        .stores()
        .memory()
        .changes(&r.view)
        .await
        .map_err(ApiError::from_store)?;
    Ok(apply(&q, rows.into_iter().map(ChangeView::from).collect()))
}

async fn changes(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Page<ChangeView>>, ApiError> {
    let q = ListQuery::from_raw(&ChangeView::SPEC, raw.as_deref())?;
    Ok(Json(changes_as(&state, &caller, &slug, &q).await?))
}

async fn change(
    State(state): State<AppState>,
    caller: Caller,
    Path((slug, id)): Path<(String, String)>,
    Query(q): Query<LayerQuery>,
) -> Result<Json<ChangeView>, ApiError> {
    // The agent is resolved first: someone else's answers `404` whatever the id says.
    let r = resolve(&state, &caller, &slug, q.layer).await?;
    let id: i64 = id
        .parse()
        .map_err(|_| ApiError::NotFound(format!("memory change {id:?} not found")))?;
    let c = state
        .stores()
        .memory()
        .change(&r.view, id)
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(|| ApiError::NotFound(format!("memory change {id} not found")))?;
    Ok(Json(c.into()))
}

async fn ack(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Json(body): Json<AckBody>,
) -> Result<Json<Value>, ApiError> {
    let which = match (body.ids, body.through_id) {
        (Some(ids), None) => MemoryAckScope::Ids(ids),
        (None, Some(id)) => MemoryAckScope::Through(id),
        _ => {
            return Err(ApiError::Unprocessable(vec![
                "give exactly one of ids or through_id".into(),
            ]));
        }
    };
    let r = resolve(&state, &caller, &slug, None).await?;
    r.check_writable(&caller)?;
    let user = caller
        .principal
        .user_id()
        .ok_or_else(|| ApiError::Forbidden("changes are acknowledged by a person".into()))?;
    let n = state
        .stores()
        .memory()
        .ack(r.view.scope, &r.view.agent, &which, user)
        .await
        .map_err(ApiError::from_store)?;
    Ok(Json(json!({"acknowledged": n})))
}

/// Every agent whose memory the caller may write, with unread changes or flagged files.
pub(crate) async fn unread_as(state: &AppState, caller: &Caller) -> Result<UnreadView, ApiError> {
    let rows = state
        .stores()
        .memory()
        .unread()
        .await
        .map_err(ApiError::from_store)?;
    let agents: Vec<UnreadAgent> = rows
        .into_iter()
        .filter(|u| authz::can_write_agent_memory(&caller.principal, &u.scope, &u.agent).is_ok())
        .map(|u| UnreadAgent {
            slug: u.agent.as_str().to_owned(),
            scope: u.scope.into(),
            unread: u.unread,
            conflicts: u.conflicts,
        })
        .collect();
    Ok(UnreadView {
        total: agents.iter().map(|a| a.unread).sum(),
        conflicts: agents.iter().map(|a| a.conflicts).sum(),
        agents,
    })
}

async fn unread(
    State(state): State<AppState>,
    caller: Caller,
    Query(NoParams {}): Query<NoParams>,
) -> Result<Json<UnreadView>, ApiError> {
    Ok(Json(unread_as(&state, &caller).await?))
}
