//! `GET /api/runs` (filtered, paged) and `GET /api/runs/{id}` with its `run_calls` — the audit
//! trail. Every field here is already redaction-safe: `RunSummary`/`RunCall` are the store's own
//! read shapes, built from columns `runtime::recorder` wrote through `http::redact` in the first
//! place (see that module's own doc); this layer only renders them as JSON.

use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::server::state::AppState;
use crate::store::{
    RunCall, RunCallerKind, RunFilter, RunOutcome, RunState, RunSummary, channel_to_str,
    outcome_to_str, state_to_str,
};

use super::convert::parse_slug;
use super::list_query::{Facet, ListQuery, ListSpec, Order, Page, SCOPE};
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/runs", get(list))
        .route("/runs/{id}", get(get_one))
        .route("/runs/{id}/cancel", post(cancel))
}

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

pub(crate) fn parse_status(s: &str) -> Result<RunState, ApiError> {
    crate::store::RunState::parse(s).ok_or_else(|| {
        ApiError::BadRequest(format!(
            "status {s:?}: expected one of queued|dispatched|running|succeeded|failed|timed_out|cancelled|\
             interrupted|expired"
        ))
    })
}

pub(crate) fn parse_outcome(s: &str) -> Result<RunOutcome, ApiError> {
    crate::store::RunOutcome::parse(s).ok_or_else(|| {
        ApiError::BadRequest(format!(
            "outcome {s:?}: expected one of ok|partial|error|denied|budget_exceeded|timeout"
        ))
    })
}

pub(crate) fn target_kind_str(k: crate::store::RunTargetKind) -> &'static str {
    match k {
        crate::store::RunTargetKind::ApiCall => "api_call",
        crate::store::RunTargetKind::Script => "script",
        crate::store::RunTargetKind::Endpoint => "endpoint",
        crate::store::RunTargetKind::Command => "command",
        crate::store::RunTargetKind::Agent => "agent",
    }
}

pub(crate) fn caller_kind_str(k: RunCallerKind) -> &'static str {
    match k {
        RunCallerKind::Session => "session",
        RunCallerKind::Oauth => "oauth",
        RunCallerKind::IdpToken => "idp_token",
        RunCallerKind::ServiceToken => "service_token",
        RunCallerKind::Cli => "cli",
        RunCallerKind::Hook => "hook",
        RunCallerKind::Schedule => "schedule",
        RunCallerKind::RunToken => "run_token",
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct RunSummaryView {
    id: Uuid,
    #[serde(flatten)]
    scope: super::access::ScopeView,
    initiator_user_id: Option<Uuid>,
    /// `None` for a trigger's run over a script (Fáze 3).
    endpoint_slug: Option<String>,
    tool_name: String,
    target_kind: &'static str,
    target_slug: String,
    /// The lifecycle (design §4).
    status: &'static str,
    /// How it came out, once finished.
    outcome: Option<&'static str>,
    parent_run_id: Option<Uuid>,
    channel: &'static str,
    calls_made: u32,
    bytes_in: u64,
    pages_fetched: u32,
    created_at: String,
    finished_at: Option<String>,
}

pub(crate) fn summary_view(s: &RunSummary) -> RunSummaryView {
    RunSummaryView {
        id: s.id,
        scope: s.scope.into(),
        initiator_user_id: s.initiator_user_id,
        endpoint_slug: s.endpoint_slug.as_ref().map(|e| e.as_str().to_owned()),
        tool_name: s.tool_name.clone(),
        target_kind: target_kind_str(s.target_kind),
        target_slug: s.target_slug.as_str().to_owned(),
        status: state_to_str(s.status),
        outcome: s.outcome.map(outcome_to_str),
        parent_run_id: s.parent_run_id,
        channel: channel_to_str(s.channel),
        calls_made: s.calls_made,
        bytes_in: s.bytes_in,
        pages_fetched: s.pages_fetched,
        created_at: s.created_at.to_rfc3339(),
        finished_at: s.finished_at.map(|t| t.to_rfc3339()),
    }
}

/// The store filter a run-log query asks for; `scope=personal` is the caller's own runs.
fn run_filter(caller: &Caller, q: &ListQuery) -> Result<RunFilter, ApiError> {
    let values = |key: &str| q.values(key).into_iter().flatten();
    Ok(RunFilter {
        scope: q.scope_kind().map(|k| match k {
            crate::model::ScopeKind::Space => crate::model::Scope::Space,
            crate::model::ScopeKind::Personal => caller.personal_scope(),
        }),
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
    })
}

/// The real logic behind `list`, reused by `server::mcp::control::runs`'s `run.list` tool — see
/// `services.rs`'s own comment. Filter, order, window and total run in SQL under the caller's run
/// visibility, so the total counts only runs the caller may read.
pub(crate) async fn list_visible(
    state: &AppState,
    caller: &Caller,
    q: &ListQuery,
) -> Result<Page<RunSummaryView>, ApiError> {
    let (runs, total) = visible_runs(state, caller, q).await?;
    Ok(q.page(runs.iter().map(summary_view).collect(), total))
}

/// A page of the runs `caller` may read and the total: `/api/runs`, `run.list`, `/api/v1/runs`.
pub(crate) async fn visible_runs(
    state: &AppState,
    caller: &Caller,
    q: &ListQuery,
) -> Result<(Vec<RunSummary>, u64), ApiError> {
    let filter = run_filter(caller, q)?;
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

async fn list(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(raw): RawQuery,
) -> Result<Json<Page<RunSummaryView>>, ApiError> {
    let q = ListQuery::from_raw(&SPEC, raw.as_deref())?;
    Ok(Json(list_visible(&state, &caller, &q).await?))
}

#[derive(Debug, Serialize)]
pub(crate) struct RunCallView {
    seq: i32,
    api_call_slug: String,
    service_slug: String,
    method: String,
    /// Already redacted at write time (`http::redact`) — see `RunDetailView`'s own doc: nothing
    /// here gets a second redaction pass.
    url_redacted: String,
    headers_redacted: Option<Value>,
    status_code: Option<u16>,
    response_bytes: Option<u64>,
    response_truncated: bool,
    error: Option<String>,
    /// The upstream's own response body, straight from the audit row — see `test_run`'s module
    /// doc for the same "raw vs. projected" reasoning applied to the run log's own history, not
    /// just a fresh test run.
    raw: Option<Value>,
}

pub(crate) fn call_view(c: &RunCall, include_raw: bool) -> RunCallView {
    RunCallView {
        seq: c.seq,
        api_call_slug: c.api_call_slug.as_str().to_owned(),
        service_slug: c.service_slug.as_str().to_owned(),
        method: c.method.to_string(),
        url_redacted: c.url_redacted.clone(),
        headers_redacted: c.headers_redacted.clone(),
        status_code: c.status_code,
        response_bytes: c.response_bytes,
        response_truncated: c.response_truncated,
        error: c.error.clone(),
        raw: c.response_body.clone().filter(|_| include_raw),
    }
}

/// The full audit record — everything `store::run::RunDetail` carries beyond
/// [`RunSummaryView`], redaction-safe by construction (every field here was already redacted at
/// write time by `runtime::recorder`/`http::redact`; this layer never re-redacts, it only renders
/// already-safe columns as JSON — re-redacting here would suggest the write-time pass can't be
/// trusted, which is exactly backwards).
///
/// `definition_snapshot` lives **only** here, never on [`RunSummaryView`]/the list route: it's
/// the full compiled api_call/script/service/budgets slice a tool ran from and can be large, and
/// a run listing has no use for it. Keep it that way — this asymmetry (everything else flat and
/// shared with the summary, this one field detail-only) is deliberate, not a gap to close later.
#[derive(Debug, Serialize)]
pub(crate) struct RunDetailView {
    #[serde(flatten)]
    summary: RunSummaryView,
    caller_kind: &'static str,
    caller_id: String,
    request_id: String,
    /// The run's frozen wall-clock start (`runtime::budget::BudgetMeter::execution_start`) — what
    /// makes a script built on `execution_start()` actually replayable from this record.
    execution_start: String,
    definition_snapshot: Value,
    definition_digest: String,
    input_redacted: Value,
    output_redacted: Option<Value>,
    errors: Option<Value>,
    budget_snapshot: Option<Value>,
    timings: Option<Value>,
    /// Ran a draft (roadmap 2c), on these versions, with this state layer.
    draft: bool,
    versions: Value,
    state_layer: Option<Uuid>,
    deadline_at: String,
    cancel_requested_at: Option<String>,
    /// The hook delivery or schedule firing the run served (Fáze 3).
    trigger_event_id: Option<Uuid>,
    /// The first `write` dispatch in its tree — a hook delivery is not retried past it.
    first_write_at: Option<String>,
    /// What a command's process did (Fáze 4): argv, exit code, signal, kill reason, byte counts.
    exec: Option<Value>,
    /// What a command's or agent's run was given (issue #51, `runtime::run_inputs`): the rendered
    /// prompt or script, the environment (secrets as `***`), the setup steps with their results
    /// (a checkout's commit) and an agent's reach. `None` for any other run.
    inputs: Option<Value>,
    calls: Vec<RunCallView>,
    /// The child runs (a nested tool, `endpoint()` calls) this caller may read.
    children: Vec<RunSummaryView>,
}

/// The real logic behind `get_one`, reused by `server::mcp::control::runs`'s `run.get` tool —
/// see `services.rs`'s own comment.
pub(crate) async fn get_visible(
    state: &AppState,
    caller: &Caller,
    id: Uuid,
    include_raw: bool,
) -> Result<RunDetailView, ApiError> {
    let visibility = super::access::run_visibility(caller);
    let runs = state.stores().run();
    let (detail, calls) = runs
        .get_with_inputs(&visibility, id)
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(|| ApiError::NotFound(format!("run {id} not found")))?;
    let children = runs
        .children(&visibility, id)
        .await
        .map_err(ApiError::from_store)?;
    Ok(RunDetailView {
        summary: summary_view(&detail.summary),
        caller_kind: caller_kind_str(detail.caller_kind),
        caller_id: detail.caller_id,
        request_id: detail.request_id,
        execution_start: detail.execution_start.to_rfc3339(),
        definition_snapshot: detail.definition_snapshot,
        definition_digest: detail.definition_digest,
        input_redacted: detail.input_redacted,
        output_redacted: detail.output_redacted,
        errors: detail.errors,
        budget_snapshot: detail.budget_snapshot,
        timings: detail.timings,
        draft: detail.draft,
        versions: detail.versions,
        state_layer: detail.state_layer,
        deadline_at: detail.deadline_at.to_rfc3339(),
        cancel_requested_at: detail.cancel_requested_at.map(|t| t.to_rfc3339()),
        trigger_event_id: detail.trigger_event_id,
        first_write_at: detail.first_write_at.map(|t| t.to_rfc3339()),
        exec: detail.exec,
        inputs: detail.inputs,
        calls: calls.iter().map(|c| call_view(c, include_raw)).collect(),
        children: children.iter().map(summary_view).collect(),
    })
}

async fn get_one(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<Uuid>,
) -> Result<Json<RunDetailView>, ApiError> {
    Ok(Json(get_visible(&state, &caller, id, true).await?))
}

/// Stops the run tree `id` belongs to: its initiator (a person or a space token) or `admin`. A
/// run the caller cannot read is "not found"; one they read but did not start is "forbidden".
/// The server running it is signalled at once; the request is also kept on the row, so the
/// sweeper stops it even when another process holds the task.
pub(crate) async fn cancel_visible(
    state: &AppState,
    caller: &Caller,
    id: Uuid,
) -> Result<Option<Uuid>, ApiError> {
    let visibility = super::access::run_visibility(caller);
    let runs = state.stores().run();
    let (detail, _) = runs
        .get(&visibility, id)
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(|| ApiError::NotFound(format!("run {id} not found")))?;
    let p = &caller.principal;
    let s = &detail.summary;
    let initiator = (p.user_id().is_some() && s.initiator_user_id == p.user_id())
        || (p.space_token_id().is_some() && s.initiator_token_id == p.space_token_id());
    if !(initiator || p.is_admin()) {
        return Err(ApiError::Forbidden(
            "only the run's initiator or an admin may cancel it".into(),
        ));
    }
    let root = runs
        .request_cancel(&visibility, id)
        .await
        .map_err(ApiError::from_store)?;
    if let Some(root) = root {
        state.runs.cancel(root);
    }
    Ok(root)
}

async fn cancel(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    cancel_visible(&state, &caller, id).await?;
    Ok(StatusCode::ACCEPTED)
}
