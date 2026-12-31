//! `invoke(tool_name, args)` — a first-class MCP tool, not a fallback, because Claude Code is
//! the primary client and `notifications/tools/list_changed` is unreliable: a client that
//! cached its tool list at session start can still reach any tool by name through `invoke`
//! without needing to notice the list changed. [`LIST_TOOLS_NAME`]'s companion tool exists for
//! the same reason — a callable way to re-check the tool set mid-session.
//!
//! [`dispatch`] is the one place `tools/call` (see [`super::handlers`]) hands off to actually
//! running something: it unwraps `invoke`'s `{tool_name, args}` wrapper (or `list_tools`'s empty
//! one) down to a plain `(name, args)` pair and a direct tool call is exactly that pair already,
//! so both shapes end up as one run in the server's [`crate::runtime::RunRegistry`], awaited until
//! it ends (the watchdog bounds the wait; the run survives a client that disconnects).

use std::sync::Arc;

use serde_json::{Value, json};

use crate::http::redact_message;
use crate::resolve::EndpointPlan;
use crate::runtime::{ExecutorError, RunResult, RunSpec};
use crate::server::identity::Caller;
use crate::server::state::AppState;
use crate::store::RunChannel;

use super::registry::{self, INVOKE_TOOL_NAME, LIST_TOOLS_NAME};

/// A tool call's result in MCP's `content`/`isError` shape, before JSON-RPC framing.
pub struct ToolCallOutcome {
    pub text: String,
    pub is_error: bool,
    /// `structuredContent` of a tool with an `outputSchema` (Rozhodnutí 7/Q7).
    pub structured: Option<Value>,
}

impl ToolCallOutcome {
    fn ok(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: false,
            structured: None,
        }
    }

    fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: true,
            structured: None,
        }
    }
}

/// Everything that keeps a `tools/call` from even reaching [`ToolCallOutcome`] — a protocol-level
/// problem (an unknown tool name, a malformed `invoke` wrapper) or a genuine internal failure
/// (the executor couldn't load an authorization or persist the run). Both are the caller's
/// [`super::handlers::tools_call`]'s job to turn into a JSON-RPC `error`, never a `200` with
/// `isError: true` — that envelope is for a tool that ran and didn't succeed, not for one that
/// was never identifiable in the first place.
pub enum DispatchError {
    UnknownTool(String),
    MissingToolName,
    Internal(String),
}

/// Resolves `name`/`arguments` (already unwrapped from the JSON-RPC `params` object) to a
/// [`ToolCallOutcome`], handling the two synthetic dispatcher tools before falling through to a
/// direct tool call.
pub async fn dispatch(
    state: &AppState,
    plan: &Arc<EndpointPlan>,
    name: &str,
    arguments: Value,
    caller: &Caller,
) -> Result<ToolCallOutcome, DispatchError> {
    match name {
        LIST_TOOLS_NAME => Ok(ToolCallOutcome::ok(list_tools_text(plan, caller))),
        INVOKE_TOOL_NAME => {
            let tool_name = arguments
                .get("tool_name")
                .and_then(Value::as_str)
                .ok_or(DispatchError::MissingToolName)?
                .to_owned();
            let inner_args = match arguments.get("args") {
                None | Some(Value::Null) => json!({}),
                Some(v) => v.clone(),
            };
            run_named_tool(state, plan, &tool_name, inner_args, caller).await
        }
        other => run_named_tool(state, plan, other, arguments, caller).await,
    }
}

async fn run_named_tool(
    state: &AppState,
    plan: &Arc<EndpointPlan>,
    name: &str,
    args: Value,
    caller: &Caller,
) -> Result<ToolCallOutcome, DispatchError> {
    // A tool this caller does not see (a nested endpoint's, gated on its owner's rights) is
    // exactly as unknown as a typo.
    let Some(tool) = plan.visible_tool(name, &caller.principal) else {
        return Err(DispatchError::UnknownTool(name.to_owned()));
    };
    let structured = registry::output_schema(plan, &tool.target).is_some();
    let spec = RunSpec {
        plan: Arc::clone(plan),
        tool: name.to_owned(),
        args,
        who: caller.principal.clone(),
        caller: caller.run_caller(),
        delegation: caller.delegation.clone(),
        channel: RunChannel::Mcp,
        // An agent's tool call (its run token, Fáze 7) is a child of the agent's run: in its tree,
        // stopped with it, read with it.
        parent: caller.agent_run.map(|run| crate::runtime::run::ParentRun {
            id: run.id,
            deadline: std::time::Instant::now()
                + child_window(
                    run.deadline_at,
                    chrono::Utc::now(),
                    state.cfg.agents.max_duration,
                ),
            lineage: Vec::new(),
            budgets: Default::default(),
            ancestors: vec![run.id],
        }),
        trigger: None,
    };
    let mut handle = match state.runs.launch(state.executor(), spec).await {
        Ok(handle) => handle,
        Err(ExecutorError::ToolNotFound { name }) => return Err(DispatchError::UnknownTool(name)),
        // Recording the run failed on our side, not the caller's — a protocol-level problem.
        Err(e @ ExecutorError::Record(_)) => {
            return Err(DispatchError::Internal(redact_message(&e.to_string())));
        }
    };
    match handle.wait(None).await {
        Some(result) => {
            let mut outcome = run_result_outcome(&result);
            if structured
                && result.succeeded()
                && result.value.as_ref().is_some_and(Value::is_object)
            {
                outcome.structured = result.value;
            }
            Ok(outcome)
        }
        None => Err(DispatchError::Internal(
            "the run ended without a result".into(),
        )),
    }
}

/// What is left of the agent run's window at `now`, never more than `ceiling`.
fn child_window(
    deadline_at: chrono::DateTime<chrono::Utc>,
    now: chrono::DateTime<chrono::Utc>,
    ceiling: std::time::Duration,
) -> std::time::Duration {
    (deadline_at - now)
        .to_std()
        .unwrap_or(std::time::Duration::ZERO)
        .min(ceiling)
}

/// [`RunResult::error`] is present iff the run did not reach [`crate::store::RunOutcome::Ok`].
fn run_result_outcome(result: &RunResult) -> ToolCallOutcome {
    let text = match &result.value {
        Some(v) => serde_json::to_string(v).unwrap_or_default(),
        None => result.error.clone().unwrap_or_default(),
    };
    if result.succeeded() {
        ToolCallOutcome::ok(text)
    } else {
        ToolCallOutcome::error(text)
    }
}

fn list_tools_text(plan: &EndpointPlan, caller: &Caller) -> String {
    serde_json::to_string(&registry::tool_list(plan, &caller.principal)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_call_never_outlives_its_agent_run() {
        let now = chrono::Utc::now();
        let ceiling = std::time::Duration::from_secs(600);
        let secs = |s| chrono::Duration::seconds(s);
        assert_eq!(
            child_window(now + secs(30), now, ceiling),
            std::time::Duration::from_secs(30)
        );
        assert_eq!(child_window(now + secs(3600), now, ceiling), ceiling);
        assert_eq!(
            child_window(now - secs(1), now, ceiling),
            std::time::Duration::ZERO
        );
    }

    #[test]
    fn ok_outcome_is_not_an_error() {
        let outcome = ToolCallOutcome::ok("hi");
        assert!(!outcome.is_error);
        assert_eq!(outcome.text, "hi");
    }

    #[test]
    fn error_outcome_is_flagged() {
        let outcome = ToolCallOutcome::error("boom");
        assert!(outcome.is_error);
    }

    #[test]
    fn run_result_ok_status_is_not_an_error_outcome() {
        let result = RunResult {
            run_id: uuid::Uuid::nil(),
            status: crate::store::RunState::Succeeded,
            outcome: Some(crate::store::RunOutcome::Ok),
            value: Some(json!({"a": 1})),
            error: None,
            failure: None,
            calls: Vec::new(),
            usage: Default::default(),
            exec: None,
            error_kind: None,
        };
        let outcome = run_result_outcome(&result);
        assert!(!outcome.is_error);
        assert_eq!(outcome.text, r#"{"a":1}"#);
    }

    #[test]
    fn run_result_non_ok_status_is_an_error_outcome() {
        let result = RunResult {
            run_id: uuid::Uuid::nil(),
            status: crate::store::RunState::Failed,
            outcome: Some(crate::store::RunOutcome::Error),
            value: None,
            error: Some("upstream failed".to_owned()),
            failure: None,
            calls: Vec::new(),
            usage: Default::default(),
            exec: None,
            error_kind: None,
        };
        let outcome = run_result_outcome(&result);
        assert!(outcome.is_error);
        assert_eq!(outcome.text, "upstream failed");
    }
}
