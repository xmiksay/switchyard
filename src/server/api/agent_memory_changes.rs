//! An agent's memory change log over the SPA's session routes (issue #65): the #64 list
//! (filtered, sorted and paged in SQL), one change with its texts, and acknowledging changes
//! (`{ids}`, at most [`MAX_ACK_IDS`], or `{through_id}`). The routes' table: `agent_memory`.

use axum::extract::{Path, Query, RawQuery, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::model::{MAX_ACK_IDS, MemoryAckScope, MemoryChangeKind, MemoryChangeQuery};
use crate::server::state::AppState;

use super::agent_memory::LayerQuery;
use super::agent_memory_views::{ChangeView, resolve};
use super::list_page::Listed;
use super::list_query::{ListQuery, Order, Page};
use super::{ApiError, Caller};

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route("/agents/{slug}/memory/changes", get(changes))
        .route("/agents/{slug}/memory/changes/ack", post(ack))
        .route("/agents/{slug}/memory/changes/{id}", get(change))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AckBody {
    #[serde(default)]
    ids: Option<Vec<i64>>,
    #[serde(default)]
    through_id: Option<i64>,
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
    let values = |key: &str| q.values(key).into_iter().flatten();
    let unread: Vec<bool> = values("unread").map(|v| v == "true").collect();
    let query = MemoryChangeQuery {
        kinds: values("kind")
            .filter_map(|k| MemoryChangeKind::parse(k))
            .collect(),
        // Both values (or neither) filter nothing.
        unread: match unread.as_slice() {
            [one] => Some(*one),
            _ => None,
        },
        terms: q.terms.clone(),
        by_file: q.sort == "file",
        ascending: q.order == Order::Asc,
        offset: q.offset,
        limit: q.limit,
        hide_live_before: r.layer_only,
    };
    let (rows, total) = state
        .stores()
        .memory()
        .changes_page(&r.view, &query)
        .await
        .map_err(ApiError::from_store)?;
    Ok(q.page(rows.into_iter().map(ChangeView::from).collect(), total))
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
        .change(&r.view, id, r.layer_only)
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
        (Some(ids), None) if ids.len() > MAX_ACK_IDS => {
            return Err(ApiError::BadRequest(format!(
                "ids: at most {MAX_ACK_IDS} in one acknowledgement; use through_id for more"
            )));
        }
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
