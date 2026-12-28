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
//! Module layout: [`schema`] (shared `inputSchema` fragments), [`support`] (arg parsing +
//! [`crate::server::error::ApiError`]-to-[`ToolOutcome`] rendering), [`registry`] (the static
//! tool descriptor list), then one file per resource — each owns both its tool descriptors and
//! its dispatch arms so the
//! two can never drift apart. Every resource's actual CRUD/validation logic lives in
//! `server::api::*`'s `pub(crate)` `_for_owner` functions (see that module's own doc); this
//! module only adapts JSON-RPC `tool_name`/`arguments` to those calls.

mod agents;
mod api_calls;
mod commands;
mod endpoints;
mod instances;
mod registry;
mod runs_tags;
mod schema;
mod schema_exec;
mod scripts;
mod services;
mod skills;
mod support;
mod vars;

use serde_json::{Value, json};

use crate::server::auth::ResolvedCredential;
use crate::server::identity::Caller;
use crate::server::state::AppState;

use super::rpc::{JsonRpcRequest, JsonRpcResponse};

const INSTRUCTIONS: &str = "\
# switchyard — control plane

This is the factory, not a curated tool endpoint: it exists so you can define the services, \
api_calls, scripts and endpoints that `/mcp/{slug}` then serves to a consuming agent. Nothing \
you define here becomes visible anywhere until an `endpoint` lists it in its `items`.

## The kinds of definition, and how they relate

- **service** — one upstream HTTP origin: base URL, allowed origins for redirects, timeouts, \
concurrency. Every api_call belongs to exactly one service.
- **api_call** — one HTTP request template against a service: method, path template, params, \
optional response projection.
- **instance** — a service bound to an authorization (how its token is obtained) by a human. \
Its *methods* are the api_calls of its service. You can list instances (`instance.list`) but \
not create or change them.
- **script** — a small Rune program composing calls to the instances named in its \
`instances` manifest: `api(\"<instance>\", \"<method>\", #{..}).await?`.
- **endpoint** — an explicit list of `items` (`{\"instance\": ..}` exposes every method of \
the instance as a tool; `{\"script\": ..}` exposes the script) at `/mcp/{that endpoint's slug}`, \
plus a write ceiling (methods above it are not tools) and a budget.

## Narrowing what a caller sees

A **projection** on an api_call rewrites its raw upstream JSON response into a smaller, named \
shape (JSONPath per field) — use it so a tool returns exactly what a calling model needs, not a \
full upstream payload it has to parse itself. **Budgets** (call count, bytes, wall-clock time, \
page count, concurrency) cap what a single run may do; a script's own budget can only narrow its \
endpoint's, never widen it.

## Credentials are not yours to attach

There is no tool here to create or change an authorization or an instance, and nothing here \
ever shows a credential. A human binds an instance to its authorization outside this API, on \
purpose (that binding is what stands between a credential and an origin it was never meant to \
authenticate against). If no instance exists for a service you defined, ask its owner to create \
one. A call through an instance without an authorization sends no credential and, against most \
real APIs, gets back a 401 — expected, not your mistake.

## Before you consider a definition done

Use `api_call.test`/`script.test` to actually run it against the real upstream and see both the \
raw response and (for an api_call with a projection) the projected shape side by side. A \
definition that has never been test-run is not done — test before moving on, and again after any \
change to its params, projection or the service it targets.

## Scope

A definition lives in your personal space (the default) or in the shared space. `*.create` \
takes `scope` (`personal` | `space`); an `editor` or `admin` may write the space, and that write \
is only a draft (a pending version) — an approver approves it in the UI; nothing here approves. `*.list`/`*.get` \
show the space plus your own personal definitions. Slugs are unique across every scope, so a \
slug someone else already uses is refused. A definition references only definitions in its own \
scope.
";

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

fn initialize_result() -> Value {
    json!({
        "protocolVersion": super::PROTOCOL_VERSION,
        "capabilities": { "tools": {} },
        "serverInfo": { "name": super::SERVER_NAME, "version": super::SERVER_VERSION },
        "instructions": INSTRUCTIONS,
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
    if let Some(o) = vars::dispatch(state, caller, name).await {
        return Some(o);
    }
    if let Some(o) = endpoints::dispatch(state, caller, name, args.clone()).await {
        return Some(o);
    }
    if let Some(o) = instances::dispatch(state, caller, name).await {
        return Some(o);
    }
    runs_tags::dispatch(state, caller, name, args).await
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
                "initialize" => JsonRpcResponse::success(req.id, initialize_result()),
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
        let result = initialize_result();
        assert!(
            result["instructions"]
                .as_str()
                .unwrap()
                .contains("control plane")
        );
    }
}
