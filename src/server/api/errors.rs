//! The Errors section (#67): `GET /api/errors/state` (what is broken now — computed live,
//! gone once fixed), `GET /api/errors/events` (what failed — read from runs, schedule firings
//! and hook deliveries, gone with them by `SY_RETENTION_DAYS`) and `GET /api/errors/count`
//! (`{state, events}` for the navigation badge, each the total of the unfiltered list). Both
//! lists follow the #64 contract. Read-only, nothing to acknowledge; session only, like every
//! `/api` route.
//!
//! **Whose items** is `authz::lists_errors` (state, firings, deliveries: the caller's own
//! personal items and the space's to an `admin`, never another user's) and
//! `authz::lists_error_runs` (runs: the space's and the caller's own, then narrowed by the run
//! log's own visibility, `access::run_visibility`).

use axum::extract::{RawQuery, State};
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;

use crate::authz;
use crate::model::{Scope, ScopeKind};
use crate::server::state::AppState;
use crate::store::{ErrorEventFilter, RunOwners};

use super::errors_state::collect;
use super::errors_tags::page_state;
use super::errors_view::{EVENTS_SPEC, EventItem, StateItem, event_kind};
use super::list_page::Listed;
use super::list_query::{ListQuery, Order, Page};
use super::object_tags::Tagged;
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/errors/state", get(state_list))
        .route("/errors/events", get(events_list))
        .route("/errors/count", get(count))
}

async fn state_list(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(raw): RawQuery,
) -> Result<Json<Page<Tagged<StateItem>>>, ApiError> {
    let q = ListQuery::from_raw(&StateItem::SPEC, raw.as_deref())?;
    let items = collect(&state, &caller, q.scope_kind()).await?.into_items();
    Ok(Json(page_state(&state, &q, items).await?))
}

/// The events `caller` is shown, narrowed by `q`'s filters.
fn event_filter(caller: &Caller, q: &ListQuery) -> ErrorEventFilter {
    let p = &caller.principal;
    let only = q.scope_kind();
    let owners = RunOwners {
        space: only != Some(ScopeKind::Personal) && authz::lists_error_runs(p, &Scope::Space),
        user: p
            .personal_scope()
            .filter(|s| only != Some(ScopeKind::Space) && authz::lists_error_runs(p, s))
            .and_then(|s| s.owner_id()),
    };
    let values = |key: &str| q.values(key).into_iter().flatten();
    ErrorEventFilter {
        runs: (owners.space || owners.user.is_some())
            .then(|| (super::access::run_visibility(caller), owners)),
        triggers: only != Some(ScopeKind::Personal) && authz::lists_errors(p, &Scope::Space),
        kinds: values("kind").filter_map(|k| event_kind(k)).collect(),
        statuses: values("status").cloned().collect(),
        terms: q.terms.clone(),
        oldest_first: q.order == Order::Asc,
    }
}

async fn events_list(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(raw): RawQuery,
) -> Result<Json<Page<EventItem>>, ApiError> {
    let q = ListQuery::from_raw(&EVENTS_SPEC, raw.as_deref())?;
    let filter = event_filter(&caller, &q);
    let store = state.stores().error_events();
    let (events, total) =
        tokio::try_join!(store.page(&filter, q.offset, q.limit), store.count(&filter))
            .map_err(ApiError::from_store)?;
    Ok(Json(q.page(
        events.into_iter().map(EventItem::from).collect(),
        total,
    )))
}

#[derive(Debug, Serialize)]
struct Counts {
    state: u64,
    events: u64,
}

async fn count(State(state): State<AppState>, caller: Caller) -> Result<Json<Counts>, ApiError> {
    let q = ListQuery::from_raw(&EVENTS_SPEC, None)?;
    let filter = event_filter(&caller, &q);
    let store = state.stores().error_events();
    let (items, events) = tokio::try_join!(collect(&state, &caller, None), async {
        store.count(&filter).await.map_err(ApiError::from_store)
    })?;
    Ok(Json(Counts {
        state: items.len() as u64,
        events,
    }))
}
