//! `script.list`/`get`/`create`/`update`/`delete`/`test` — a small Rune program calling the
//! methods of the instances in its `instances` manifest, as a single tool, for logic a single
//! HTTP call can't express.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::server::api::dto::ScriptCreate;
use crate::server::api::scripts;
use crate::server::api::test_run::run_script_test;
use crate::server::identity::Caller;
use crate::server::state::AppState;

use super::ToolOutcome;
use super::schema::{access_schema, budgets_schema, params_array_schema, slug_schema, with_slug};
use super::support::{LIST_RESULT, list_args, list_schema};
use super::support::{SlugArgs, api_error_outcome, outcome_of, parse_args};
use crate::server::api::dto::ScriptView;
use crate::server::api::list_page::Listed;

fn pack_script_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "source": {
                "type": "string",
                "description": "Rune source, compiled as a function body. Call a method (an \
                    api_call of the instance's service) with \
                    `api(\"<instance>\", \"<method>\", #{..}).await?` (single call), \
                    `api_many(\"<instance>\", \"<method>\", [#{..}, ...]).await?` (a fan-out \
                    batch) or `api_try(..)` (failure inline) — the instance must be listed in \
                    `instances`, below. Every declared param is a local variable; an \
                    optional one the caller omitted (with no default) is `()`, so test it with \
                    `match x { () => .., v => .. }`. Passing `()` for an api_call param that is \
                    optional or has a default omits it. `endpoint(\"<endpoint>\", \"<tool>\", \
                    #{..}).await?` calls a tool of an endpoint listed in `endpoints` (a child \
                    run). `state_get`/`state_set`/`state_delete`/`state_compare`/`state_cas` \
                    keep values between runs."
            },
            "params": params_array_schema(),
            "instances": {
                "type": "array",
                "items": {"type": "string"},
                "description": "Instances (see instance.list) the script may call with \
                    api(\"<instance>\", \"<method>\", #{..}). Only these, and only methods \
                    within the exposing endpoint's write ceiling, are reachable from this script."
            },
            "endpoints": {
                "type": "array",
                "items": {"type": "string"},
                "description": "Endpoints the script may call with endpoint(\"<endpoint>\", \
                    \"<tool>\", #{..}) — each tool under that endpoint's own ceiling and \
                    aliases. A personal script may name space endpoints you may call."
            },
            "commands": {
                "type": "array",
                "items": {"type": "string"},
                "description": "Commands the script may run with command(\"<command>\", \
                    #{..}).await? — each a child run on a runner (its value is the command's \
                    $SY_RESULT). Same scope as the script."
            },
            "agents": {
                "type": "array",
                "items": {"type": "string"},
                "description": "Agents the script may start with agent(\"<agent>\", #{..}) \
                    (a detached run; agent_status(id) reads it, agent_send(id, text) talks to \
                    a session it started)."
            },
            "access": access_schema("script"),
            "budgets": budgets_schema(),
            "description": {
                "type": "string",
                "description": "What a calling model reads to decide whether and how to call \
                    the resulting tool. Without one, the tool falls back to a generic \
                    \"script: <name>\" label."
            },
            "output_schema": {
                "type": ["object", "boolean"],
                "description": "Mandatory JSON Schema (draft 2020-12) the script's value must \
                    conform to; a run whose value does not fails `output_schema_violation`. \
                    `{}` accepts any value; a schema with `\"type\": \"object\"` becomes \
                    the tool's MCP `outputSchema`."
            }
        },
        "required": ["source", "output_schema"]
    })
}

#[derive(Deserialize)]
struct TestArgs {
    slug: String,
    endpoint: String,
    /// Missing or `null`: `{}` (issue #10).
    #[serde(default)]
    args: Option<Value>,
    /// Raw upstream bodies are opt-in here (issue #9): a paging run's can be megabytes.
    #[serde(default)]
    include_raw: Option<bool>,
}

pub(super) fn descriptors() -> Vec<Value> {
    let create_schema = with_slug("script", pack_script_schema());
    vec![
        json!({
            "name": "script.list",
            "description": format!("List every script you own.{LIST_RESULT}"),
            "inputSchema": list_schema(&<ScriptView as Listed>::SPEC)
        }),
        json!({
            "name": "script.get",
            "description": "Get one script by slug.",
            "inputSchema": {
                "type": "object",
                "properties": {"slug": slug_schema("script")},
                "required": ["slug"]
            }
        }),
        json!({
            "name": "script.create",
            "description": "Define a new Rune script composing calls to existing instances \
                into a single tool. Every instance it names in `instances` must already exist. \
                List it in an endpoint's items to expose it as a tool; test it with script.test \
                first.",
            "inputSchema": create_schema.clone()
        }),
        json!({
            "name": "script.update",
            "description": "Replace an existing script's definition.",
            "inputSchema": create_schema
        }),
        json!({
            "name": "script.delete",
            "description": "Delete a script. Refused if an endpoint alias still references it.",
            "inputSchema": {
                "type": "object",
                "properties": {"slug": slug_schema("script")},
                "required": ["slug"]
            }
        }),
        json!({
            "name": "script.test",
            "description": "Run a script for real, through a named endpoint that exposes it, \
                and return its result plus every upstream call it made along the way (status \
                code and size; raw bodies with include_raw) or, on failure, a structured error with line/column \
                and a source snippet when the engine has one. A failed call carries the same \
                {kind, message, status} error object the script saw — also for a call refused \
                before any request (bad arguments, call budget). Use this before considering \
                any script definition done.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "slug": slug_schema("script"),
                    "endpoint": {
                        "type": "string",
                        "description": "Slug of an endpoint whose items already list this \
                            script."
                    },
                    "args": {
                        "type": "object",
                        "description": "Arguments for the script's own model-visible params. \
                            Omitted: {}."
                    },
                    "include_raw": {
                        "type": "boolean",
                        "description": "Also return each call's raw upstream body (default \
                            false: a paging script's can be megabytes); status_code and \
                            response_bytes are always returned."
                    }
                },
                "required": ["slug", "endpoint"]
            }
        }),
    ]
}

pub(super) async fn dispatch(
    state: &AppState,
    caller: &Caller,
    name: &str,
    args: Value,
) -> Option<ToolOutcome> {
    Some(match name {
        "script.list" => match list_args(&<ScriptView as Listed>::SPEC, &args) {
            Ok(q) => outcome_of(scripts::list_visible(state, caller, &q).await),
            Err(o) => o,
        },
        "script.get" => match parse_args::<SlugArgs>(args) {
            Ok(a) => outcome_of(scripts::get_visible(state, caller, &a.slug).await),
            Err(o) => o,
        },
        "script.create" => match parse_args::<ScriptCreate>(args) {
            Ok(a) => outcome_of(scripts::create_as(state, caller, a.scope, a.slug, a.def).await),
            Err(o) => o,
        },
        "script.update" => match parse_args::<ScriptCreate>(args) {
            Ok(a) => outcome_of(scripts::update_as(state, caller, a.slug, a.def).await),
            Err(o) => o,
        },
        "script.delete" => match parse_args::<SlugArgs>(args) {
            Ok(a) => outcome_of(
                scripts::delete_as(state, caller, a.slug)
                    .await
                    .map(|status| {
                        json!({"deleted": true, "pending": status == axum::http::StatusCode::ACCEPTED})
                    }),
            ),
            Err(o) => o,
        },
        "script.test" => match parse_args::<TestArgs>(args) {
            Ok(a) => test(state, caller, a).await,
            Err(o) => o,
        },
        _ => return None,
    })
}

async fn test(state: &AppState, caller: &Caller, a: TestArgs) -> ToolOutcome {
    let Ok(endpoint_slug) = a.endpoint.parse() else {
        return ToolOutcome::error(format!("invalid endpoint slug {:?}", a.endpoint));
    };
    let Ok(script_slug) = a.slug.parse() else {
        return ToolOutcome::error(format!("invalid script slug {:?}", a.slug));
    };
    match run_script_test(
        state,
        &endpoint_slug,
        &script_slug,
        crate::server::api::test_run::TestOptions {
            args: a.args,
            include_raw: a.include_raw.unwrap_or(false),
        },
        caller,
    )
    .await
    {
        Ok(result) => super::support::ok_value(result),
        Err(err) => api_error_outcome(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_descriptor_mentions_a_pack_format_1_key() {
        for d in super::super::registry::descriptors() {
            let text = d.to_string();
            for stale in ["callable", "tag_expr", "auth_provider"] {
                assert!(
                    !text.contains(stale),
                    "tool {:?} mentions {stale:?}: {text}",
                    d["name"]
                );
            }
        }
    }

    #[test]
    fn script_schema_takes_an_instances_manifest() {
        let schema = pack_script_schema();
        assert_eq!(schema["properties"]["instances"]["type"], json!("array"));
        assert!(schema["properties"]["callable"].is_null());
    }

    #[test]
    fn every_descriptor_has_a_name_description_and_input_schema() {
        for d in descriptors() {
            assert!(d["name"].as_str().is_some());
            assert!(d["description"].as_str().is_some_and(|s| !s.is_empty()));
            assert_eq!(d["inputSchema"]["type"], json!("object"));
        }
    }
}
