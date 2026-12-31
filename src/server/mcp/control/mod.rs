//! The control plane: bare `POST /mcp`, the factory an authoring agent (typically Claude Code)
//! talks to in order to build the curated tools `/mcp/{slug}` then serves. Reachable only by a
//! [`crate::store::ServiceTokenRecord`] minted with `control_plane: true` — see
//! [`crate::server::auth::ResolvedCredential`] and [`super::resolve_control_plane`] for how that
//! capability is checked before any method here runs.
//!
//! **Accepted trade-off, stated plainly.** An agent that can create a [`crate::model::Service`]
//! can create an egress channel: [`services::dispatch`]'s `service.create`/`service.update` take
//! an arbitrary `base_url`/`origin_allowlist`, and any origin they've been sent to becomes a
//! reachable target for a subsequent `api_call` this same agent (or another with the same
//! capability) defines against it. Nothing in this module vets that origin — the user reviews the
//! calls being made, and that review is the control. This means I2's "reachable origins are
//! computable before execution" describes what the definitions on file happen to say, not a
//! guarantee about where an agent *could* eventually route data — an agent could always define a
//! service pointed anywhere. That is the accepted shape of the risk, not a gap to close later
//! (Decision, per the plan authorizing this module).
//!
//! **Instances, authorizations and external apps are read-only here** (R2b/T12; I4, I5). An
//! authorization holds or obtains a credential, and an instance binds it to an origin — both are
//! a signed-in human's choice in `/api`. This surface only lists their metadata
//! (`instance.list`, `authorization.list`: slugs, kinds, the service and origin, never a
//! credential) so an agent can name an existing instance in an endpoint's `items` or a script's
//! `instances` manifest. An instance created on a pack import or by a human with no authorization
//! sends no credential; the upstream's `401` is recorded like any other non-2xx response.
//!
//! **Commands, skills and agents (Fáze 12)** are written here like scripts — personal at once, a
//! space one only as a draft — and previewed and test-run under exactly `/api`'s rules (the same
//! `server::api::*` caller functions). A test waits at most [`MAX_WAIT_S`] (under the router's
//! request timeout), then answers `pending`. Their secrets are scope variables named in `vars`:
//! `var.list` shows names only, and no tool sets a value.
//!
//! **Agent memory (issue #65)**: `agent.memory.list|get` read it, with `/api`'s rights; nothing
//! here writes it.
//!
//! **Script state (issue #81)**: `state.list|get|set|ttl|delete` browse and edit what scripts stored,
//! with `/api/state`'s rights; a `hash` entry's value is never shown.
//!
//! Module layout: [`schema`] (shared `inputSchema` fragments), [`support`] (arg parsing +
//! [`crate::server::error::ApiError`]-to-[`ToolOutcome`] rendering), [`registry`] (the static
//! tool descriptor list), then one file per resource — each owns both its tool descriptors and
//! its dispatch arms so the
//! two can never drift apart. Every resource's actual CRUD/validation logic lives in
//! `server::api::*`'s `pub(crate)` `_for_owner` functions (see that module's own doc); this
//! module only adapts JSON-RPC `tool_name`/`arguments` to those calls.

mod agent_memory;
mod agents;
mod api_calls;
mod commands;
mod endpoints;
mod facets;
mod instances;
mod instructions;
mod registry;
mod runs;
mod schema;
mod schema_exec;
mod script_state;
mod scripts;
mod services;
mod skills;
mod support;
mod tags;
mod vars;

use serde_json::{Value, json};

use crate::server::auth::ResolvedCredential;
use crate::server::identity::Caller;
use crate::server::state::AppState;

use super::rpc::{JsonRpcRequest, JsonRpcResponse};

/// How long a `*.test` waits for its run by default, and at most — under the router's
/// 120 s request timeout. A run still going then is answered `pending` and goes on.
const DEFAULT_WAIT_S: u64 = 60;
const MAX_WAIT_S: u64 = 100;

fn wait_of(wait_s: Option<u64>) -> std::time::Duration {
    std::time::Duration::from_secs(wait_s.unwrap_or(DEFAULT_WAIT_S).clamp(1, MAX_WAIT_S))
}

/// A `*.test` answer for a run that outlived its wait.
fn pending_run(run_id: uuid::Uuid) -> Value {
    json!({
        "run_id": run_id,
        "pending": true,
        "hint": "the run goes on; read its end with run.get",
    })
}

/// A `*.delete` answer: `pending` when it only proposed a space deletion (a draft).
fn deleted(status: axum::http::StatusCode) -> Value {
    json!({"deleted": true, "pending": status == axum::http::StatusCode::ACCEPTED})
}

/// A tool call's result in MCP's `content`/`isError` shape, before JSON-RPC framing — the
/// control-plane analogue of [`super::invoke::ToolCallOutcome`], kept as its own (identically
/// shaped) type rather than imported: the two dispatch trees are otherwise fully independent, and
/// importing one two-field struct across that boundary would buy nothing over restating it.
pub(super) struct ToolOutcome {
    pub(super) text: String,
    pub(super) is_error: bool,
}

impl ToolOutcome {
    fn ok(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: false,
        }
    }

    fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: true,
        }
    }
}

fn tool_envelope(outcome: ToolOutcome) -> Value {
    let mut result = json!({ "content": [{ "type": "text", "text": outcome.text }] });
    if outcome.is_error {
        result["isError"] = json!(true);
    }
    result
}

fn initialize_result(base_url: &str) -> Value {
    json!({
        "protocolVersion": super::PROTOCOL_VERSION,
        "capabilities": { "tools": {} },
        "serverInfo": { "name": super::SERVER_NAME, "version": super::SERVER_VERSION },
        "instructions": instructions::text(base_url),
    })
}

fn tools_list() -> Value {
    json!({ "tools": registry::descriptors() })
}

/// Tries every resource module's `dispatch` in turn until one recognizes `name`; `None` from all
/// of them is "no such tool", not "no such resource" — the caller renders that as a JSON-RPC
/// `-32602`, matching the data plane's own unknown-tool-name shape.
async fn dispatch(
    state: &AppState,
    caller: &Caller,
    name: &str,
    args: Value,
) -> Option<ToolOutcome> {
    if let Some(o) = services::dispatch(state, caller, name, args.clone()).await {
        return Some(o);
    }
    if let Some(o) = api_calls::dispatch(state, caller, name, args.clone()).await {
        return Some(o);
    }
    if let Some(o) = scripts::dispatch(state, caller, name, args.clone()).await {
        return Some(o);
    }
    if let Some(o) = commands::dispatch(state, caller, name, args.clone()).await {
        return Some(o);
    }
    if let Some(o) = skills::dispatch(state, caller, name, args.clone()).await {
        return Some(o);
    }
    if let Some(o) = agents::dispatch(state, caller, name, args.clone()).await {
        return Some(o);
    }
    if let Some(o) = agent_memory::dispatch(state, caller, name, args.clone()).await {
        return Some(o);
    }
    if let Some(o) = vars::dispatch(state, caller, name, &args).await {
        return Some(o);
    }
    if let Some(o) = endpoints::dispatch(state, caller, name, args.clone()).await {
        return Some(o);
    }
    if let Some(o) = instances::dispatch(state, caller, name, &args).await {
        return Some(o);
    }
    if let Some(o) = tags::dispatch(state, caller, name, args.clone()).await {
        return Some(o);
    }
    if let Some(o) = script_state::dispatch(state, caller, name, args.clone()).await {
        return Some(o);
    }
    if let Some(o) = facets::dispatch(state, caller, name, &args).await {
        return Some(o);
    }
    runs::dispatch(state, caller, name, args).await
}

async fn tools_call(
    id: Option<Value>,
    state: &AppState,
    caller: &Caller,
    params: Option<Value>,
) -> JsonRpcResponse {
    let Some(params) = params else {
        return JsonRpcResponse::error(id, -32602, "Missing params");
    };
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    match dispatch(state, caller, name, arguments).await {
        Some(outcome) => JsonRpcResponse::success(id, tool_envelope(outcome)),
        None => JsonRpcResponse::error(id, -32602, format!("Unknown tool: {name}")),
    }
}

/// Entry point [`super::handle_control_plane`] calls once a caller has already been
/// authenticated — `credential.control_plane` is checked here, not by the caller, so it gates
/// exactly the same three methods (`initialize`, `tools/list`, `tools/call`) [`super::resolve_plan`]
/// gates on the data plane and *only* those: an unrelated method (or a malformed one, handled one
/// level up alongside `notifications/initialized`) still gets its own ordinary response
/// regardless of the capability, matching how a restricted data-plane token's grant check never
/// runs for anything but those same three methods either.
pub(super) async fn dispatch_method(
    state: &AppState,
    credential: &ResolvedCredential,
    req: JsonRpcRequest,
) -> JsonRpcResponse {
    match req.method.as_str() {
        "initialize" | "tools/list" | "tools/call" => {
            if let Err(resp) = super::resolve_control_plane(credential, &req.id) {
                return resp;
            }
            match req.method.as_str() {
                "initialize" => {
                    JsonRpcResponse::success(req.id, initialize_result(&state.cfg.base_url))
                }
                "tools/list" => JsonRpcResponse::success(req.id, tools_list()),
                _ => tools_call(req.id, state, &credential.caller, req.params).await,
            }
        }
        other => JsonRpcResponse::error(req.id, -32601, format!("Method not found: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ok_outcome_envelope_omits_is_error() {
        let env = tool_envelope(ToolOutcome::ok("fine"));
        assert!(env.get("isError").is_none());
        assert_eq!(env["content"][0]["text"], "fine");
    }

    #[test]
    fn error_outcome_envelope_sets_is_error_true() {
        let env = tool_envelope(ToolOutcome::error("boom"));
        assert_eq!(env["isError"], json!(true));
    }

    #[test]
    fn tools_list_is_non_empty_and_every_name_is_unique() {
        let list = tools_list();
        let tools = list["tools"].as_array().expect("tools array");
        assert!(!tools.is_empty());
        let mut names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        let unique_count = {
            names.sort_unstable();
            names.dedup();
            names.len()
        };
        assert_eq!(
            unique_count,
            tools.len(),
            "duplicate tool name in the registry"
        );
    }

    #[test]
    fn a_wait_is_bounded_below_the_request_timeout() {
        assert_eq!(wait_of(None).as_secs(), DEFAULT_WAIT_S);
        assert_eq!(wait_of(Some(0)).as_secs(), 1);
        assert_eq!(wait_of(Some(10_000)).as_secs(), MAX_WAIT_S);
        const { assert!(MAX_WAIT_S < 120) };
    }

    #[test]
    fn initialize_result_names_the_control_plane() {
        let result = initialize_result("http://h:8080");
        assert!(
            result["instructions"]
                .as_str()
                .unwrap()
                .contains("control plane")
        );
    }

    /// The skill documents every control-plane tool by name, so a new tool fails here until the
    /// skill (`skills/switchyard/`) says what it is for.
    #[test]
    fn the_skill_names_every_tool() {
        let text: String = crate::server::skill::files()
            .expect("the skill bundle")
            .into_values()
            .collect();
        let list = tools_list();
        let missing: Vec<&str> = list["tools"]
            .as_array()
            .expect("tools array")
            .iter()
            .filter_map(|t| t["name"].as_str())
            .filter(|name| !text.contains(&format!("`{name}`")))
            .collect();
        assert!(
            missing.is_empty(),
            "tools the skill does not name: {missing:?}"
        );
    }
}
