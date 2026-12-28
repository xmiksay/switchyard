//! Shared plumbing for `POST /api/api_calls/{slug}/test` and `POST /api/scripts/{slug}/test` —
//! the part of the admin API that makes a definition *editable*: run it for real, against the
//! real upstream, and show what came back next to what the model would actually see.
//!
//! A test run is an ordinary run (roadmap 2d, `channel = test`): it goes through the server's
//! [`crate::runtime::RunRegistry`] like an MCP `tools/call`, so budgets, the SSRF guard, the
//! watchdog, redaction and the audit record all apply exactly as they do there. The run's
//! [`crate::runtime::RunResult`] already carries a script's structured failure and every call it
//! made; the raw upstream bodies come from the run's own `run_calls` rows — only when the caller
//! asks (`include_raw`, issue #9: a paging script's raw bodies can be megabytes), while
//! `status_code` and `response_bytes` are always there. Missing `args` mean `{}` (issue #10),
//! as for `tools/call`. Both delegate on the caller's own token.

use crate::model::Scope;
use std::sync::Arc;

use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::model::Slug;
use crate::resolve::plan::{PlannedTool, ToolTarget};
use crate::resolve::{EndpointPlan, ResolveError};
use crate::runtime::{ExecutorError, RunResult, RunSpec, TriggerEvent};
use crate::script::ScriptFailure;
use crate::server::state::AppState;
use crate::store::{RunChannel, RunOutcome, RunState, RunVisibility, Stores};

use super::draft_run::{Target, draft_plan};
pub use super::test_run_views::ScriptCallView;
use super::test_run_views::script_call_views;
use super::{ApiError, Caller};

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

/// The plan a test run executes: the draft's, when anything involved is pending (only its author
/// may run it, `draft_run`), else production's (approver or admin for a space endpoint).
async fn plan_for_test(
    state: &AppState,
    caller: &Caller,
    endpoint_slug: &Slug,
    target: Target<'_>,
) -> Result<Arc<EndpointPlan>, ApiError> {
    let scope = super::access::readable(
        state,
        caller,
        super::access::Kind::Endpoint,
        endpoint_slug.as_str(),
    )
    .await?;
    if scope.is_space()
        && let Some(plan) = draft_plan(state, caller, endpoint_slug, target).await?
    {
        return Ok(Arc::new(plan));
    }
    resolve_plan(
        state,
        test_scope(state, caller, endpoint_slug).await?,
        endpoint_slug,
    )
    .await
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
        ToolTarget::Nested { .. } | ToolTarget::Command(_) | ToolTarget::Agent(_) => false,
    })
}

/// What a test run takes besides its target: `args` (missing or `null` = `{}`, #10) and
/// whether to return raw upstream bodies (#9).
#[derive(Debug, Clone, Default)]
pub struct TestOptions {
    pub args: Option<Value>,
    pub include_raw: bool,
}

impl TestOptions {
    fn args(&self) -> Value {
        match &self.args {
            None | Some(Value::Null) => json!({}),
            Some(v) => v.clone(),
        }
    }
}

/// A test run's spec (`channel = test`).
pub(crate) fn spec(caller: &Caller, plan: Arc<EndpointPlan>, tool: &str, args: Value) -> RunSpec {
    RunSpec {
        plan,
        tool: tool.to_owned(),
        args,
        who: caller.principal.clone(),
        caller: caller.run_caller(),
        delegation: caller.delegation.clone(),
        channel: RunChannel::Test,
        parent: None,
        trigger: None,
    }
}

/// Runs `tool` of `plan` as a test run and waits for its end. `trigger` is a replayed hook
/// delivery (Fáze 3): the script's `event()`.
pub(crate) async fn run_test(
    state: &AppState,
    caller: &Caller,
    plan: Arc<EndpointPlan>,
    tool: &str,
    args: Value,
    trigger: Option<TriggerEvent>,
) -> Result<RunResult, ApiError> {
    match run_test_bounded(state, caller, plan, tool, args, trigger, None).await? {
        Waited::Done(result) => Ok(*result),
        Waited::Pending(_) => Err(ApiError::Internal),
    }
}

/// A test run's end, or — when `max_wait` passed first — its id: the run goes on (dropping
/// the handle never cancels it) and `run.get` / `GET /api/runs/{id}` reads it later.
pub(crate) enum Waited {
    Done(Box<RunResult>),
    Pending(Uuid),
}

/// [`run_test`] waiting at most `max_wait` (`None`: until the end, which the watchdog bounds).
pub(crate) async fn run_test_bounded(
    state: &AppState,
    caller: &Caller,
    plan: Arc<EndpointPlan>,
    tool: &str,
    args: Value,
    trigger: Option<TriggerEvent>,
    max_wait: Option<std::time::Duration>,
) -> Result<Waited, ApiError> {
    let spec = RunSpec {
        trigger,
        ..spec(caller, plan, tool, args)
    };
    let mut handle = state
        .runs
        .launch(state.executor(), spec)
        .await
        .map_err(|e| match e {
            ExecutorError::ToolNotFound { .. } => ApiError::BadRequest(e.to_string()),
            ExecutorError::Record(e) => ApiError::from_store(e),
        })?;
    let id = handle.id();
    match handle.wait(max_wait).await {
        Some(result) => Ok(Waited::Done(Box::new(result))),
        None if max_wait.is_some() => Ok(Waited::Pending(id)),
        None => Err(ApiError::Internal),
    }
}

#[derive(Debug, Serialize)]
pub struct ApiCallTestResult {
    pub run_id: Uuid,
    pub status: RunState,
    pub outcome: Option<RunOutcome>,
    /// The value after the api_call's own projection (if any) was applied — what a real MCP
    /// caller would see.
    pub projected: Option<Value>,
    /// The upstream's own response body, straight from the audit row — unprojected, so an
    /// author can see exactly what a projection kept or dropped. Only with `include_raw`.
    pub raw: Option<Value>,
    pub status_code: Option<u16>,
    pub response_bytes: Option<u64>,
    pub error: Option<String>,
}

/// `POST /api/api_calls/{slug}/test`.
pub async fn run_api_call_test(
    state: &AppState,
    endpoint_slug: &Slug,
    api_call_slug: &Slug,
    opts: TestOptions,
    caller: &Caller,
) -> Result<ApiCallTestResult, ApiError> {
    let plan = plan_for_test(state, caller, endpoint_slug, Target::ApiCall(api_call_slug)).await?;
    let tool = find_tool(&plan, false, api_call_slug)
        .ok_or_else(|| {
            ApiError::NotFound(format!(
                "api_call {:?} is not exposed by endpoint {:?}",
                api_call_slug.as_str(),
                endpoint_slug.as_str()
            ))
        })?
        .clone();
    let result = run_test(
        state,
        caller,
        Arc::clone(&plan),
        &tool.name,
        opts.args(),
        None,
    )
    .await?;
    let call = last_run_call(&state.stores(), result.run_id).await?;
    Ok(ApiCallTestResult {
        run_id: result.run_id,
        status: result.status,
        outcome: result.outcome,
        projected: result.value,
        raw: call
            .as_ref()
            .filter(|_| opts.include_raw)
            .and_then(|c| c.response_body.clone()),
        status_code: call.as_ref().and_then(|c| c.status_code),
        response_bytes: call.as_ref().and_then(|c| c.response_bytes),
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

#[derive(Debug, Serialize)]
pub struct ScriptTestResult {
    pub run_id: Uuid,
    pub status: RunState,
    pub outcome: Option<RunOutcome>,
    /// The script's own returned value — `None` exactly when `failure` is `Some`.
    pub value: Option<Value>,
    /// Every call the script made, in input order (`run_calls.seq`) — including ones refused
    /// before reaching the upstream, and kept when the script itself then failed.
    pub calls: Vec<ScriptCallView>,
    /// Present on failure: kind, message, and — when the engine could locate it in the source —
    /// line, column and a source snippet with a caret. See `script::errors::ScriptFailure`.
    pub failure: Option<ScriptFailure>,
}

/// `POST /api/scripts/{slug}/test`.
pub async fn run_script_test(
    state: &AppState,
    endpoint_slug: &Slug,
    script_slug: &Slug,
    opts: TestOptions,
    caller: &Caller,
) -> Result<ScriptTestResult, ApiError> {
    let plan = plan_for_test(state, caller, endpoint_slug, Target::Script(script_slug)).await?;
    let tool = find_tool(&plan, true, script_slug)
        .ok_or_else(|| {
            ApiError::NotFound(format!(
                "script {:?} is not exposed by endpoint {:?}",
                script_slug.as_str(),
                endpoint_slug.as_str()
            ))
        })?
        .clone();
    script_test(
        state,
        caller,
        plan,
        &tool.name,
        script_slug,
        opts.args(),
        opts.include_raw,
        None,
    )
    .await
}

/// Test-runs script tool `tool` of `plan` and shapes its result — through an endpoint, or a
/// replayed hook delivery over the script's own package (Fáze 3).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn script_test(
    state: &AppState,
    caller: &Caller,
    plan: Arc<EndpointPlan>,
    tool: &str,
    script_slug: &Slug,
    args: Value,
    include_raw: bool,
    trigger: Option<TriggerEvent>,
) -> Result<ScriptTestResult, ApiError> {
    let result = run_test(state, caller, Arc::clone(&plan), tool, args, trigger).await?;
    let calls = script_call_views(
        &state.stores(),
        &plan,
        script_slug,
        result.run_id,
        &result.calls,
        include_raw,
    )
    .await?;
    let failure = match (&result.failure, result.status) {
        (Some(f), _) => Some(f.clone()),
        // Stopped from outside (watchdog, cancel): no script failure, but no value either.
        (None, RunState::TimedOut | RunState::Cancelled) => Some(ScriptFailure::terminated(
            result.error.clone().unwrap_or_default(),
        )),
        (None, _) => None,
    };
    Ok(ScriptTestResult {
        run_id: result.run_id,
        status: result.status,
        outcome: result.outcome,
        value: result.value,
        calls,
        failure,
    })
}
