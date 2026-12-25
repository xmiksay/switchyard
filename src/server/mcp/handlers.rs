//! `tools/list` and `tools/call` — the two methods that need a resolved [`EndpointPlan`], as
//! opposed to `initialize`/`notifications/initialized`, which [`super`] handles directly. Split
//! out to keep that file under the workspace's file-size cap.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::http::redact_message;
use crate::resolve::EndpointPlan;
use crate::server::identity::Caller;
use crate::server::state::AppState;

use super::invoke::{self, DispatchError, ToolCallOutcome};
use super::registry;
use super::rpc::JsonRpcResponse;

pub(super) fn tools_list(
    id: Option<Value>,
    plan: &EndpointPlan,
    caller: &Caller,
) -> JsonRpcResponse {
    JsonRpcResponse::success(id, registry::tool_list(plan, &caller.principal))
}

/// `tools/call`: parses the `{name, arguments}` params object, dispatches through
/// [`invoke::dispatch`], and turns the result into the MCP `content`/`isError` envelope — or, for
/// a protocol-level problem, a JSON-RPC `error` instead. Getting that split backwards (a business
/// failure as a JSON-RPC error, or a genuinely malformed request as `isError: true`) is the most
/// common MCP implementation bug, per the chunk brief this module was built from.
pub(super) async fn tools_call(
    id: Option<Value>,
    state: &AppState,
    plan: &Arc<EndpointPlan>,
    caller: &Caller,
    params: Option<Value>,
) -> JsonRpcResponse {
    let Some(params) = params else {
        return JsonRpcResponse::error(id, -32602, "Missing params");
    };
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let arguments = match params.get("arguments") {
        None | Some(Value::Null) => json!({}),
        Some(v) => v.clone(),
    };

    // `server::auth::authenticate_bearer` resolves either an OAuth 2.1 access token or a static
    // service token, and `caller.kind` (`CallerKind::Oauth`/`CallerKind::ServiceToken`) already
    // says which — `From<CallerKind> for RunCallerKind` (`server::identity`) is the one place
    // that mapping is written down.
    match invoke::dispatch(state, plan, name, arguments, caller).await {
        Ok(outcome) => JsonRpcResponse::success(id, tool_envelope(outcome)),
        Err(DispatchError::UnknownTool(name)) => {
            JsonRpcResponse::error(id, -32602, format!("Unknown tool: {name}"))
        }
        Err(DispatchError::MissingToolName) => JsonRpcResponse::error(
            id,
            -32602,
            format!(
                "{} requires a `tool_name` argument",
                registry::INVOKE_TOOL_NAME
            ),
        ),
        Err(DispatchError::Internal(message)) => {
            JsonRpcResponse::error(id, -32000, redact_message(&message))
        }
    }
}

/// Wraps a [`ToolCallOutcome`] into the MCP `tools/call` result envelope: `isError` is present
/// (and `true`) only on failure — a successful call omits the key entirely rather than sending
/// `isError: false`, matching how every MCP client actually checks it (`if (result.isError)`).
fn tool_envelope(outcome: ToolCallOutcome) -> Value {
    let mut result = json!({
        "content": [{ "type": "text", "text": outcome.text }]
    });
    if outcome.is_error {
        result["isError"] = json!(true);
    }
    if let Some(structured) = outcome.structured {
        result["structuredContent"] = structured;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ok_outcome_envelope_omits_is_error() {
        let outcome = ToolCallOutcome {
            text: "fine".to_owned(),
            is_error: false,
            structured: Some(json!({"a": 1})),
        };
        let env = tool_envelope(outcome);
        assert!(env.get("isError").is_none());
        assert_eq!(env["content"][0]["text"], "fine");
        assert_eq!(env["structuredContent"], json!({"a": 1}));
    }

    #[test]
    fn error_outcome_envelope_sets_is_error_true() {
        let outcome = ToolCallOutcome {
            text: "boom".to_owned(),
            is_error: true,
            structured: None,
        };
        let env = tool_envelope(outcome);
        assert_eq!(env["isError"], json!(true));
        assert_eq!(env["content"][0]["text"], "boom");
    }
}
