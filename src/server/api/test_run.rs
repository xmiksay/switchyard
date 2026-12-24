//! Shared plumbing for `POST /api/api_calls/{slug}/test` and `POST /api/scripts/{slug}/test` —
//! the part of the admin API that makes a definition *editable*: run it for real, against the
//! real upstream, and show what came back next to what the model would actually see.
//!
//! The api_call path calls [`crate::runtime::Executor::run_tool`] directly, unmodified — budgets,
//! the SSRF guard, redaction and the audit record all apply exactly as they do for a real MCP
//! `tools/call`. Its return value only ever carries the *projected* result, though, so
//! [`run_api_call_test`] re-reads the run's own persisted `run_calls` row afterwards to recover
//! the raw upstream response body — see that function's doc.
//!
//! The script path cannot go through `Executor::run_tool` unmodified: a script failure's line,
//! column and source snippet ([`ScriptFailure`], `script::errors`) are exactly what
//! `Executor::run_tool` discards — its `Err(e)` arm folds a script failure down to `e.to_string()`
//! (`RunScriptError`'s `Display`, which never repeats structural detail already carried in typed
//! fields) before handing back a `RunResult`, whose `error` field is a plain `Option<String>`
//! shared by every caller of `run_tool` — widening it to carry a structured [`ScriptFailure`]
//! would change that shape for all of them, not just this route. [`run_script_test`] instead
//! calls the same `pub` building blocks `Executor::run_tool` is built from (`BudgetMeter`,
//! `RunCredentials`, `ConcurrencyLimits`, `recorder::record`) — the identical pipeline, assembled
//! here so the structured [`ScriptFailure`] reaches the response body. Both delegate on the
//! signed-in user's own session grant.
//!
//! Both paths persist exactly one `runs` row, same as any other tool call — a test run is a real
//! run.

use crate::model::Scope;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::model::Slug;
use crate::resolve::plan::{PlannedTool, ToolTarget};
use crate::resolve::{EndpointPlan, ResolveError};
use crate::runtime::budget::BudgetMeter;
use crate::runtime::credentials::RunCredentials;
use crate::runtime::dispatch::{self, CallName, DispatchContext};
use crate::runtime::fanout::ConcurrencyLimits;
use crate::runtime::partial::BatchEntry;
use crate::runtime::recorder::{RunRecord, record};
use crate::runtime::{Executor, RunStatusView};
use crate::script::{RunScriptError, ScriptFailure};
use crate::server::state::AppState;
use crate::store::{RunCall, RunCaller, RunStatus, RunVisibility, Stores};

use super::{ApiError, Caller};

/// A test run records `RunCallerKind::Session` (this route runs only behind the session
/// extractor); the `admin-test:` prefix on `caller_id` keeps it distinct in the audit trail.
fn test_run_caller(caller: &Caller) -> RunCaller {
    RunCaller {
        id: format!("admin-test:{}", caller.id()),
        ..caller.run_caller()
    }
}

/// The endpoint's scope, if `caller` may test-run through it: test-running executes for real,
/// so a space endpoint takes approver or admin and a personal one its owner (`authz`).
async fn test_scope(
    state: &AppState,
    caller: &Caller,
    endpoint_slug: &Slug,
) -> Result<Scope, ApiError> {
    super::access::testable(
        state,
        caller,
        super::access::Kind::Endpoint,
        endpoint_slug.as_str(),
    )
    .await
}

fn to_status_view(status: RunStatus) -> RunStatusView {
    match status {
        RunStatus::Ok => RunStatusView::Ok,
        RunStatus::Partial => RunStatusView::Partial,
        RunStatus::Error => RunStatusView::Error,
        RunStatus::Denied => RunStatusView::Denied,
        RunStatus::BudgetExceeded => RunStatusView::BudgetExceeded,
        RunStatus::Timeout => RunStatusView::Timeout,
    }
}

pub async fn resolve_plan(
    state: &AppState,
    scope: Scope,
    endpoint_slug: &Slug,
) -> Result<Arc<EndpointPlan>, ApiError> {
    state
        .plans
        .get_or_build(&state.stores(), scope, endpoint_slug)
        .await
        .map_err(|e| match e {
            ResolveError::EndpointNotFound { .. } => ApiError::NotFound(e.to_string()),
            other => ApiError::BadRequest(other.to_string()),
        })
}

/// Finds the tool this endpoint exposes for the api_call/script named `target_slug`. The test
/// routes address a definition by its own slug, but a plan's tools are looked up by *tool name*
/// (`EndpointPlan::tool`), which can differ from the slug under an `endpoint_aliases` rename.
pub fn find_tool<'a>(
    plan: &'a EndpointPlan,
    want_script: bool,
    target_slug: &Slug,
) -> Option<&'a PlannedTool> {
    plan.tools.iter().find(|t| match &t.target {
        ToolTarget::Method { method, .. } => !want_script && method == target_slug,
        ToolTarget::Script(s) => want_script && s == target_slug,
    })
}

#[derive(Debug, Serialize)]
pub struct ApiCallTestResult {
    pub run_id: Uuid,
    pub status: RunStatusView,
    /// The value after the api_call's own projection (if any) was applied — what a real MCP
    /// caller would see.
    pub projected: Option<Value>,
    /// The upstream's own response body for this call, straight from the audit row —
    /// unprojected, so an author can see exactly what a projection kept or dropped.
    pub raw: Option<Value>,
    pub error: Option<String>,
}

/// `POST /api/api_calls/{slug}/test`. See this module's doc for why `raw` is a second read
/// (`store::RunStore::get`) rather than something `Executor::run_tool`'s own return value
/// already carries.
pub async fn run_api_call_test(
    state: &AppState,
    endpoint_slug: &Slug,
    api_call_slug: &Slug,
    args: Value,
    caller: &Caller,
) -> Result<ApiCallTestResult, ApiError> {
    let plan = resolve_plan(
        state,
        test_scope(state, caller, endpoint_slug).await?,
        endpoint_slug,
    )
    .await?;
    let tool = find_tool(&plan, false, api_call_slug).ok_or_else(|| {
        ApiError::NotFound(format!(
            "api_call {:?} is not exposed by endpoint {:?}",
            api_call_slug.as_str(),
            endpoint_slug.as_str()
        ))
    })?;

    let executor = Executor::new(state.stores(), state.upstream.clone(), state.ssrf_policy())
        .with_state_limits(state.cfg.state)
        .with_minter(state.minter.clone());
    let result = executor
        .run_tool(
            &plan,
            &tool.name,
            args,
            test_run_caller(caller),
            caller.delegation.clone(),
        )
        .await
        .map_err(|e| ApiError::BadRequest(e.to_string()))?;

    let raw = last_run_call(&state.stores(), result.run_id)
        .await?
        .and_then(|c| c.response_body);

    Ok(ApiCallTestResult {
        run_id: result.run_id,
        status: result.status,
        projected: result.value,
        raw,
        error: result.error,
    })
}

async fn last_run_call(
    stores: &Stores,
    run_id: Uuid,
) -> Result<Option<crate::store::RunCall>, ApiError> {
    let found = stores
        .run()
        .get(&RunVisibility::All, run_id)
        .await
        .map_err(ApiError::from_store)?;
    Ok(found.and_then(|(_, calls)| calls.into_iter().next_back()))
}

/// One `api()`/`api_many()`/`api_try()` item the script made. A call refused before any HTTP
/// request (argument validation, the run's call budget) has no `run_calls` row, so it is listed
/// from the run's in-memory entries instead — `status_code`/`response_bytes`/`raw` all `None`,
/// `error` set.
#[derive(Debug, Serialize)]
pub struct ScriptCallView {
    pub seq: i32,
    pub api_call_slug: String,
    pub service_slug: String,
    pub status_code: Option<u16>,
    pub response_bytes: Option<u64>,
    pub raw: Option<Value>,
    /// The same tagged `{kind, message, status, ...}` object the script itself saw
    /// (`runtime::error_object`); `None` for a successful call.
    pub error: Option<Value>,
}

#[derive(Debug, Serialize)]
pub struct ScriptTestResult {
    pub run_id: Uuid,
    pub status: RunStatusView,
    /// The script's own returned value — `None` exactly when `failure` is `Some`.
    pub value: Option<Value>,
    /// Every call the script made, in input order (`run_calls.seq`) — including ones refused
    /// before reaching the upstream, and kept when the script itself then failed.
    pub calls: Vec<ScriptCallView>,
    /// Present on failure: kind, message, and — when the engine could locate it in the source —
    /// line, column and a source snippet with a caret. See `script::errors::ScriptFailure`.
    pub failure: Option<ScriptFailure>,
}

/// `POST /api/scripts/{slug}/test`. See this module's doc for why this assembles the same
/// budget/auth/concurrency/recorder pieces `Executor::run_tool` uses internally, rather than
/// calling `Executor::run_tool` itself: only this path lets a failure keep its structured
/// [`ScriptFailure`] instead of collapsing to a display string.
pub async fn run_script_test(
    state: &AppState,
    endpoint_slug: &Slug,
    script_slug: &Slug,
    args: Value,
    caller: &Caller,
) -> Result<ScriptTestResult, ApiError> {
    let plan = resolve_plan(
        state,
        test_scope(state, caller, endpoint_slug).await?,
        endpoint_slug,
    )
    .await?;
    let tool = find_tool(&plan, true, script_slug).ok_or_else(|| {
        ApiError::NotFound(format!(
            "script {:?} is not exposed by endpoint {:?}",
            script_slug.as_str(),
            endpoint_slug.as_str()
        ))
    })?;
    let script = plan.scripts.get(script_slug).ok_or(ApiError::Internal)?;

    let stores = state.stores();
    let started = Instant::now();
    // A test run delegates on the signed-in user's own session grant (identity §4).
    let credentials = RunCredentials::new(
        state.minter.clone(),
        Some(stores.clone()),
        caller.delegation.clone(),
    );
    let policy = state.ssrf_policy();
    let ctx = DispatchContext {
        pool: &state.upstream,
        policy: &policy,
        credentials: &credentials,
        // Mirrors `Executor::new`'s own default (`runtime/mod.rs`) — no separate opinion here.
        max_redirects: 5,
    };
    let limits = ConcurrencyLimits::build(&plan, tool.budgets.max_concurrency);
    let meter = BudgetMeter::new(tool.budgets);

    let host = crate::script::ScriptHost {
        engine: crate::script::default_engine(),
        plan: &plan,
        ctx: &ctx,
        limits: &limits,
        meter: &meter,
        state: Some(crate::script::StateAccess {
            store: stores.state(),
            scope: plan.scope,
            limits: state.cfg.state,
        }),
    };
    let run = crate::script::run_script(&host, script_slug, script, args.clone()).await;

    let (status, output_redacted) = match &run.outcome {
        Ok(value) => (RunStatus::Ok, Some(value.clone())),
        Err(_) => (RunStatus::Error, None),
    };

    let run_id = record(
        &stores,
        RunRecord {
            plan: &plan,
            tool,
            caller: test_run_caller(caller),
            delegation: &caller.delegation,
            request_id: Uuid::new_v4().to_string(),
            args,
            output_redacted,
            status,
            entries: &run.calls,
            meter: &meter,
            elapsed: Some(started.elapsed()),
        },
    )
    .await
    .map_err(ApiError::from_store)?;

    let calls = script_call_views(&stores, &plan, script_slug, run_id, &run.calls).await?;
    let status_view = to_status_view(status);

    Ok(match run.outcome {
        Ok(value) => ScriptTestResult {
            run_id,
            status: status_view,
            value: Some(value),
            calls,
            failure: None,
        },
        Err(err) => ScriptTestResult {
            run_id,
            status: status_view,
            value: None,
            calls,
            failure: Some(to_script_failure(err)),
        },
    })
}

fn to_script_failure(err: RunScriptError) -> ScriptFailure {
    match err {
        RunScriptError::Args(e) => ScriptFailure::runtime(format!("arguments: {e}")),
        RunScriptError::Script(f) => f,
    }
}

/// Walks the run's entries (the script's own call order) and enriches each with its persisted
/// `run_calls` row when there is one — the row is what holds the redacted response body.
async fn script_call_views(
    stores: &Stores,
    plan: &EndpointPlan,
    script_slug: &Slug,
    run_id: Uuid,
    entries: &[BatchEntry],
) -> Result<Vec<ScriptCallView>, ApiError> {
    let found = stores
        .run()
        .get(&RunVisibility::All, run_id)
        .await
        .map_err(ApiError::from_store)?;
    let mut rows: BTreeMap<i32, RunCall> = found
        .map(|(_, calls)| calls)
        .unwrap_or_default()
        .into_iter()
        .map(|c| (c.seq, c))
        .collect();
    Ok(entries
        .iter()
        .map(|entry| {
            let seq = entry.index as i32;
            let error = entry.outcome.error_object();
            match rows.remove(&seq) {
                Some(c) => ScriptCallView {
                    seq,
                    api_call_slug: c.api_call_slug.as_str().to_owned(),
                    service_slug: c.service_slug.as_str().to_owned(),
                    status_code: c.status_code,
                    response_bytes: c.response_bytes,
                    raw: c.response_body,
                    error,
                },
                None => {
                    // An entry only exists once the bridge already resolved its alias, so this
                    // lookup cannot miss; the alias itself is the fallback if it ever did.
                    let planned = entry.name.split_once('.').and_then(|(i, m)| {
                        let name = CallName::Method {
                            instance: i.to_owned(),
                            method: m.to_owned(),
                        };
                        dispatch::resolve(plan, Some(script_slug), &name).ok()
                    });
                    ScriptCallView {
                        seq,
                        api_call_slug: planned.map_or_else(
                            || entry.name.clone(),
                            |(_, p)| p.api_call.slug.as_str().to_owned(),
                        ),
                        service_slug: planned
                            .map(|(_, p)| p.service.slug.as_str().to_owned())
                            .unwrap_or_default(),
                        status_code: None,
                        response_bytes: None,
                        raw: None,
                        error,
                    }
                }
            }
        })
        .collect())
}
