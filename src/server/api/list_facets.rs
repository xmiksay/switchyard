//! Facet values (issue #80): the values an open-valued facet (a model, a time zone, an author,
//! a service, …) takes across a whole list, each with how many rows carry it — so a filter can
//! offer more than the shown page holds. `GET /api/facets/{list}/{field}`, `GET
//! /api/v1/facets/runs/{field}` and MCP `list.facets` take the list's own query parameters and
//! count the rows the list would answer — after its visibility rule and every other filter —
//! with the facet's own filter left out (else it would offer only what is already chosen). The
//! most frequent [`TOP`] values, ties by value; `truncated` says more exist.
//!
//! An in-memory list counts the rows its own caller function composes (`list_visible`,
//! `list_as`) over a window of everything; the run log groups in SQL under the same `WHERE`
//! (`store::RunStore::endpoint_counts`).

use std::collections::{BTreeMap, BTreeSet};

use axum::extract::{Path, RawQuery, State};
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;
use serde_json::Value;

use crate::server::state::AppState;

use super::changes::{self, SetView};
use super::dto::{AgentView, ApiCallView};
use super::grants::{self, GrantView};
use super::instances::InstanceView;
use super::list_index;
use super::list_page::Listed;
use super::list_query::{ListQuery, ListSpec};
use super::schedules::{self, ScheduleView};
use super::script_state::{self, BLANK_PARTITION, blank_in_args};
use super::script_state_args::blank_in_query;
use super::script_state_views::StateKeyView;
use super::{ApiError, Caller, agents, api_calls, instances, runs_query};

/// How many values a facet offers at most.
pub(crate) const TOP: usize = 100;

/// The lists with facet values, by their `/api` path: every list of the contract
/// ([`list_index::LISTS`]) with an open-valued facet. [`values_as`] has an arm for each.
pub(crate) fn lists() -> impl Iterator<Item = (&'static str, &'static ListSpec)> {
    list_index::LISTS
        .iter()
        .copied()
        .filter(|(_, spec)| spec.facets.iter().any(|f| f.is_open()))
}

/// The spec of one of [`lists`], by its `/api` path.
pub(crate) fn spec_of(list: &str) -> Option<&'static ListSpec> {
    lists()
        .find(|(name, _)| *name == list)
        .map(|(_, spec)| spec)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct FacetCount {
    pub value: String,
    pub count: u64,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct FacetValues {
    pub field: &'static str,
    pub values: Vec<FacetCount>,
    /// More values exist than `values` holds.
    pub truncated: bool,
}

/// A request's list parameters: a URL query or an MCP tool's arguments.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Params<'a> {
    Raw(Option<&'a str>),
    Args(&'a Value),
}

impl Params<'_> {
    fn query(&self, spec: &ListSpec) -> Result<ListQuery, ApiError> {
        match self {
            Params::Raw(raw) => ListQuery::from_raw(spec, *raw),
            Params::Args(args) => ListQuery::from_args(spec, args),
        }
    }

    fn blank_partition(&self) -> bool {
        match self {
            Params::Raw(raw) => blank_in_query(*raw),
            Params::Args(args) => blank_in_args(args),
        }
    }
}

/// `spec`'s open-valued facets: the fields facet values answer for.
pub(crate) fn open_facets(spec: &ListSpec) -> Vec<&'static str> {
    spec.facets
        .iter()
        .filter(|f| f.is_open())
        .map(|f| f.key)
        .collect()
}

/// `field` as one of `spec`'s open-valued facets, and the query whose rows it counts: the
/// facet's own filter left out, every row in the window, neither sorted nor tagged.
pub(crate) fn prepare(
    spec: &ListSpec,
    params: Params<'_>,
    field: &str,
) -> Result<(&'static str, ListQuery), ApiError> {
    let open = open_facets(spec);
    let key = open.iter().find(|k| **k == field).copied().ok_or_else(|| {
        ApiError::BadRequest(format!(
            "field {field:?}: this list's open-valued facets are {}",
            open.join("|")
        ))
    })?;
    let mut q = params.query(spec)?;
    q.facets.remove(key);
    q.offset = 0;
    q.limit = u64::MAX;
    q.count_only = true;
    Ok((key, q))
}

/// The top values of counts already grouped, most frequent first, then by value.
pub(crate) fn top(
    field: &'static str,
    counts: impl IntoIterator<Item = (String, u64)>,
) -> FacetValues {
    let mut values: Vec<FacetCount> = counts
        .into_iter()
        .map(|(value, count)| FacetCount { value, count })
        .collect();
    values.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.value.cmp(&b.value)));
    let truncated = values.len() > TOP;
    values.truncate(TOP);
    FacetValues {
        field,
        values,
        truncated,
    }
}

/// Counts each value once per row that carries it (a change set's entries may repeat one).
pub(crate) fn count_rows(
    field: &'static str,
    rows: impl IntoIterator<Item = Vec<String>>,
) -> FacetValues {
    let mut counts: BTreeMap<String, u64> = BTreeMap::new();
    for row in rows {
        for v in row.into_iter().collect::<BTreeSet<_>>() {
            *counts.entry(v).or_default() += 1;
        }
    }
    top(field, counts)
}

/// Counts `field` over the rows one in-memory list answers for `params`.
macro_rules! rows {
    ($view:ty, $params:expr, $field:expr, |$q:ident| $list:expr, |$row:ident| $facet:expr) => {{
        let (key, $q) = prepare(&<$view>::SPEC, $params, $field)?;
        let page = $list.await?;
        Ok(count_rows(
            key,
            page.items.iter().map(|$row| $facet.facet(key)),
        ))
    }};
}

/// The values of `field` across `list` as `caller` may read it — the one entry point of every
/// surface. An unknown list is `404`, a field that is not one of its open-valued facets `400`.
pub(crate) async fn values_as(
    state: &AppState,
    caller: &Caller,
    list: &str,
    field: &str,
    params: Params<'_>,
) -> Result<FacetValues, ApiError> {
    match list {
        "agents" => rows!(
            AgentView,
            params,
            field,
            |q| agents::agents::list_visible(state, caller, &q),
            |r| r.view
        ),
        "api_calls" => rows!(
            ApiCallView,
            params,
            field,
            |q| api_calls::list_visible(state, caller, &q),
            |r| r.view
        ),
        "instances" => rows!(
            InstanceView,
            params,
            field,
            |q| instances::list_visible(state, caller, &q),
            |r| r.view
        ),
        "schedules" => rows!(
            ScheduleView,
            params,
            field,
            |q| schedules::list_visible(state, caller, &q),
            |r| r.view
        ),
        "grants" => rows!(
            GrantView,
            params,
            field,
            |q| grants::list_as(state, caller, &q),
            |r| r
        ),
        "changes" => rows!(
            SetView,
            params,
            field,
            |q| changes::list_as(state, caller, &q),
            |r| r
        ),
        "state" => {
            if params.blank_partition() {
                return Err(ApiError::BadRequest(BLANK_PARTITION.into()));
            }
            rows!(
                StateKeyView,
                params,
                field,
                |q| script_state::list_as(state, caller, &q),
                |r| r
            )
        }
        "runs" => {
            let (key, q) = prepare(&runs_query::SPEC, params, field)?;
            let counts = runs_query::endpoint_counts(state, caller, &q, TOP as u64 + 1).await?;
            Ok(top(key, counts))
        }
        _ => {
            let known: Vec<&str> = lists().map(|(name, _)| name).collect();
            Err(ApiError::NotFound(format!(
                "list {list:?}: facet values exist for {}",
                known.join("|")
            )))
        }
    }
}

pub fn router() -> Router<AppState> {
    Router::new().route("/facets/{list}/{field}", get(values))
}

async fn values(
    State(state): State<AppState>,
    caller: Caller,
    Path((list, field)): Path<(String, String)>,
    RawQuery(raw): RawQuery,
) -> Result<Json<FacetValues>, ApiError> {
    let params = Params::Raw(raw.as_deref());
    Ok(Json(
        values_as(&state, &caller, &list, &field, params).await?,
    ))
}

#[cfg(test)]
#[path = "list_facets_tests.rs"]
mod tests;
