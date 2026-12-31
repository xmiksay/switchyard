//! The run log's query (issues #64, #79): what `/api/runs`, MCP `run.list` and `/api/v1/runs`
//! accept and the one SQL page under the caller's run visibility they all answer from.

use crate::server::state::AppState;
use crate::store::{RunFilter, RunOutcome, RunState, RunSummary};

use super::convert::parse_slug;
use super::list_query::{Facet, ListQuery, ListSpec, Order, SCOPE};
use super::{ApiError, Caller};

/// The run log's list contract (issue #64): no tags and no text, newest first.
pub(crate) const SPEC: ListSpec = ListSpec {
    tags: false,
    text: false,
    facets: &[
        SCOPE,
        Facet::free("endpoint"),
        Facet::of(
            "status",
            &[
                "queued",
                "dispatched",
                "running",
                "succeeded",
                "failed",
                "timed_out",
                "cancelled",
                "interrupted",
                "expired",
            ],
        ),
        Facet::of(
            "outcome",
            &[
                "ok",
                "partial",
                "error",
                "denied",
                "budget_exceeded",
                "timeout",
            ],
        ),
    ],
    sorts: &["created_at"],
    default_sort: "created_at",
    default_order: Order::Desc,
};

fn parse_status(s: &str) -> Result<RunState, ApiError> {
    crate::store::RunState::parse(s).ok_or_else(|| {
        ApiError::BadRequest(format!(
            "status {s:?}: expected one of queued|dispatched|running|succeeded|failed|timed_out|cancelled|\
             interrupted|expired"
        ))
    })
}

fn parse_outcome(s: &str) -> Result<RunOutcome, ApiError> {
    crate::store::RunOutcome::parse(s).ok_or_else(|| {
        ApiError::BadRequest(format!(
            "outcome {s:?}: expected one of ok|partial|error|denied|budget_exceeded|timeout"
        ))
    })
}

/// The store filter a run-log query asks for; `scope=personal` is the caller's own runs, and
/// `None` (nothing matches) for a caller without a person — a space token has no personal runs.
fn run_filter(caller: &Caller, q: &ListQuery) -> Result<Option<RunFilter>, ApiError> {
    let values = |key: &str| q.values(key).into_iter().flatten();
    let scope = q.scope_kind().map(|k| match k {
        crate::model::ScopeKind::Space => Some(crate::model::Scope::Space),
        crate::model::ScopeKind::Personal => caller.principal.personal_scope(),
    });
    let filter = RunFilter {
        scope: scope.flatten(),
        endpoint_slugs: values("endpoint")
            .map(|s| parse_slug(s))
            .collect::<Result<_, _>>()
            .map_err(ApiError::BadRequest)?,
        statuses: values("status")
            .map(|s| parse_status(s))
            .collect::<Result<_, _>>()?,
        outcomes: values("outcome")
            .map(|s| parse_outcome(s))
            .collect::<Result<_, _>>()?,
        oldest_first: q.order == Order::Asc,
        limit: q.limit,
        offset: q.offset,
    };
    Ok((scope != Some(None)).then_some(filter))
}

/// A page of the runs `caller` may read and the total: `/api/runs`, `run.list`, `/api/v1/runs`.
pub(crate) async fn visible_runs(
    state: &AppState,
    caller: &Caller,
    q: &ListQuery,
) -> Result<(Vec<RunSummary>, u64), ApiError> {
    let Some(filter) = run_filter(caller, q)? else {
        return Ok((Vec::new(), 0));
    };
    let visibility = super::access::run_visibility(caller);
    let store = state.stores().run();
    let runs = store
        .list(&visibility, &filter)
        .await
        .map_err(ApiError::from_store)?;
    let total = store
        .count(&visibility, &filter)
        .await
        .map_err(ApiError::from_store)?;
    Ok((runs, total))
}

/// The `endpoint` facet's values (#80): the endpoints of the runs `caller` may read that `q`
/// keeps, each with its count, at most `limit` — the same `WHERE` as [`visible_runs`].
pub(crate) async fn endpoint_counts(
    state: &AppState,
    caller: &Caller,
    q: &ListQuery,
    limit: u64,
) -> Result<Vec<(String, u64)>, ApiError> {
    let Some(filter) = run_filter(caller, q)? else {
        return Ok(Vec::new());
    };
    let visibility = super::access::run_visibility(caller);
    state
        .stores()
        .run()
        .endpoint_counts(&visibility, &filter, limit)
        .await
        .map_err(ApiError::from_store)
}
