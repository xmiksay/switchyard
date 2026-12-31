//! The Errors section (#67): `GET /api/errors/state` (what is broken now — computed live,
//! gone once fixed), `GET /api/errors/events` (what failed — read from runs, schedule firings
//! and hook deliveries, gone with them by `SY_RETENTION_DAYS`; test and draft runs are no
//! errors) and `GET /api/errors/count` (the navigation badges: [`Counts`]). Both lists follow
//! the #64 contract. Read-only, nothing to acknowledge; session only, like every `/api` route.
//!
//! **Whose items** is `authz::lists_errors` (state: the caller's own personal items and the
//! space's to an `admin`, never another user's), `authz::error_triggers` (firings and
//! deliveries: every one to an `admin`, a trigger's to its `review` claim's holder) and
//! `authz::lists_error_runs` (runs: the space's and the caller's own, then narrowed by the run
//! log's own visibility, `access::run_visibility`).

use std::collections::BTreeMap;

use axum::extract::{RawQuery, State};
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;

use crate::authz::{self, ErrorTriggers};
use crate::model::{Scope, ScopeKind, TriggerKind};
use crate::server::state::AppState;
use crate::store::{ErrorEventFilter, ErrorEventKind, ErrorTarget, RunOwners, TriggerSlugs};

use super::errors_state::collect;
use super::errors_tags::page_state;
use super::errors_view::{EVENTS_SPEC, EventItem, StateItem};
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
    // Triggers are space-only (Fáze H).
    let triggers = |kind| match authz::error_triggers(p, kind) {
        _ if only == Some(ScopeKind::Personal) => TriggerSlugs::default(),
        ErrorTriggers::All => TriggerSlugs::All,
        ErrorTriggers::Only(slugs) => {
            TriggerSlugs::Only(slugs.into_iter().map(|s| s.as_str().to_owned()).collect())
        }
    };
    ErrorEventFilter {
        runs: (owners.space || owners.user.is_some())
            .then(|| (super::access::run_visibility(caller), owners)),
        schedules: triggers(TriggerKind::Schedule),
        hooks: triggers(TriggerKind::Hook),
        kinds: values("kind")
            .filter_map(|k| ErrorEventKind::parse(k))
            .collect(),
        statuses: values("status").cloned().collect(),
        targets: values("target")
            .filter_map(|t| ErrorTarget::parse(t))
            .collect(),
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

/// One badge: a kind's broken state and its failed events.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
struct KindCount {
    state: u64,
    events: u64,
}

/// `GET /api/errors/count`: every badge kind ([`ErrorTarget::NAMES`], zeros included) and the
/// totals of the two unfiltered lists. Each state item and each event counts on exactly one
/// kind, so the kinds add up to the totals; the totals stay the lists' own `total`s either way.
#[derive(Debug, Serialize)]
struct Counts {
    kinds: BTreeMap<&'static str, KindCount>,
    state: u64,
    events: u64,
}

impl Counts {
    fn new(
        state: impl IntoIterator<Item = ErrorTarget>,
        events: BTreeMap<ErrorTarget, u64>,
    ) -> Self {
        let mut kinds: BTreeMap<&'static str, KindCount> = ErrorTarget::NAMES
            .into_iter()
            .map(|k| (k, KindCount::default()))
            .collect();
        let mut out_state = 0;
        for target in state {
            kinds.entry(target.as_str()).or_default().state += 1;
            out_state += 1;
        }
        let mut out_events = 0;
        for (target, n) in events {
            kinds.entry(target.as_str()).or_default().events += n;
            out_events += n;
        }
        Self {
            kinds,
            state: out_state,
            events: out_events,
        }
    }
}

async fn count(State(state): State<AppState>, caller: Caller) -> Result<Json<Counts>, ApiError> {
    let q = ListQuery::from_raw(&EVENTS_SPEC, None)?;
    let filter = event_filter(&caller, &q);
    let store = state.stores().error_events();
    let (items, events) = tokio::try_join!(collect(&state, &caller, None), async {
        store
            .count_by_target(&filter)
            .await
            .map_err(ApiError::from_store)
    })?;
    Ok(Json(Counts::new(items.targets(), events)))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn every_kind_is_listed_and_the_totals_add_up() {
        let events = BTreeMap::from([(ErrorTarget::Endpoint, 3), (ErrorTarget::Hook, 1)]);
        let counts = Counts::new(
            [
                ErrorTarget::Runner,
                ErrorTarget::Endpoint,
                ErrorTarget::Runner,
            ],
            events,
        );
        let v = json!(counts);
        assert_eq!(v["state"], 3);
        assert_eq!(v["events"], 4);
        assert_eq!(v["kinds"]["endpoint"], json!({"state": 1, "events": 3}));
        assert_eq!(v["kinds"]["runner"], json!({"state": 2, "events": 0}));
        assert_eq!(v["kinds"]["script"], json!({"state": 0, "events": 0}));
        let names: Vec<&str> = counts.kinds.keys().copied().collect();
        let mut sorted = ErrorTarget::NAMES.to_vec();
        sorted.sort_unstable();
        assert_eq!(names, sorted, "every kind, in a stable order");
    }
}
