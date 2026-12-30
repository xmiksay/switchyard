//! `api_call.list`/`get`/`create`/`update`/`delete`/`test` — one HTTP request template against a
//! service; a *method* of every instance over that service, and an MCP tool once an endpoint
//! lists such an instance in its items.
//!
//! **No auth field appears here at all** — an api_call carries no credential: the instance it is
//! called through decides that (its authorization, bound by a human), so there is nothing this
//! surface could expose, force or preserve.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::server::api::api_calls;
use crate::server::api::dto::ApiCallCreate;
use crate::server::api::test_run::run_api_call_test;
use crate::server::identity::Caller;
use crate::server::state::AppState;

use super::ToolOutcome;
use super::schema::{
    pagination_schema, params_array_schema, projection_schema, slug_schema, with_slug,
};
use super::support::{LIST_RESULT, list_args, list_schema};
use super::support::{SlugArgs, api_error_outcome, outcome_of, parse_args};
use crate::server::api::dto::ApiCallView;
use crate::server::api::list_page::Listed;

fn pack_api_call_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "service": slug_schema("The owning service's"),
            "method": {
                "type": "string",
                "description": "HTTP method, e.g. \"GET\", \"POST\"."
            },
            "path_template": {
                "type": "string",
                "description": "URL path, appended to the service's base_url path (base_url \
                    \"https://host/api/v1\" + \"/items/{id}\" requests \
                    \"https://host/api/v1/items/{id}\"). \"{name}\" placeholders bind to this \
                    api_call's own `path`-location params."
            },
            "query_fixed": {
                "type": "object",
                "additionalProperties": {"type": "string"},
                "description": "Query parameters sent on every call, not caller-controlled."
            },
            "body_template": {
                "description": "A JSON request body template; `body`-location params splice \
                    into it by JSON pointer."
            },
            "access": {
                "enum": ["read", "write"],
                "description": "Must be at or below the exposing endpoint's own write_ceiling."
            },
            "idempotent": {"type": "boolean", "default": false},
            "projection": projection_schema(),
            "pagination": pagination_schema(),
            "timeout_ms": {"type": "integer"},
            "max_response_bytes": {"type": "integer"},
            "params": params_array_schema(),
            "description": {
                "type": "string",
                "description": "What a calling model reads to decide whether and how to call \
                    the resulting tool. Worth writing carefully — without one, the tool's \
                    description falls back to a bare \"METHOD path (access on service)\"."
            }
        },
        "required": ["service", "method", "path_template", "access"]
    })
}

/// The subset of `api_call.test`'s params `parse_args` actually needs — a plain `{slug,
/// endpoint, args}`, not the full create/update shape.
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
    let create_schema = with_slug("api_call", pack_api_call_schema());
    vec![
        json!({
            "name": "api_call.list",
            "description": format!("List every api_call you own.{LIST_RESULT}"),
            "inputSchema": list_schema(&<ApiCallView as Listed>::SPEC)
        }),
        json!({
            "name": "api_call.get",
            "description": "Get one api_call by slug.",
            "inputSchema": {
                "type": "object",
                "properties": {"slug": slug_schema("api_call")},
                "required": ["slug"]
            }
        }),
        json!({
            "name": "api_call.create",
            "description": "Define a new HTTP request template against a service. Has no \
                credential attached: the instance it is called through decides that. It is a \
                method of every instance over its service, a tool once an endpoint lists such \
                an instance in its items; test it with api_call.test first.",
            "inputSchema": create_schema.clone()
        }),
        json!({
            "name": "api_call.update",
            "description": "Replace an existing api_call's definition (cannot move it to a \
                different service — delete and recreate instead). Credentials live on \
                instances, which this tool can neither see nor change.",
            "inputSchema": create_schema
        }),
        json!({
            "name": "api_call.delete",
            "description": "Delete an api_call. Refused if a script or an endpoint alias still \
                references it.",
            "inputSchema": {
                "type": "object",
                "properties": {"slug": slug_schema("api_call")},
                "required": ["slug"]
            }
        }),
        json!({
            "name": "api_call.test",
            "description": "Run an api_call for real against its live upstream, through a named \
                endpoint that exposes it, and return the projected shape a caller would actually see, \
                the upstream status code and response size, and (with include_raw) the raw \
                upstream response. Use \
                this before considering any api_call definition done, and again after any change \
                to its params, projection or service.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "slug": slug_schema("api_call"),
                    "endpoint": {
                        "type": "string",
                        "description": "Slug of an endpoint whose items already list an \
                            instance of this api_call's service."
                    },
                    "args": {
                        "type": "object",
                        "description": "Arguments for the api_call's own model-visible params, \
                            as tools/call would send them. Omitted: {}."
                    },
                    "include_raw": {
                        "type": "boolean",
                        "description": "Also return the raw upstream body (default false); \
                            status_code and response_bytes are always returned."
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
        "api_call.list" => match list_args(&<ApiCallView as Listed>::SPEC, &args) {
            Ok(q) => outcome_of(api_calls::list_visible(state, caller, &q).await),
            Err(o) => o,
        },
        "api_call.get" => match parse_args::<SlugArgs>(args) {
            Ok(a) => outcome_of(api_calls::get_visible(state, caller, &a.slug).await),
            Err(o) => o,
        },
        "api_call.create" => match parse_args::<ApiCallCreate>(args) {
            Ok(a) => outcome_of(api_calls::create_as(state, caller, a.scope, a.slug, a.def).await),
            Err(o) => o,
        },
        "api_call.update" => match parse_args::<ApiCallCreate>(args) {
            Ok(a) => outcome_of(api_calls::update_as(state, caller, a.slug, a.def).await),
            Err(o) => o,
        },
        "api_call.delete" => match parse_args::<SlugArgs>(args) {
            Ok(a) => outcome_of(
                api_calls::delete_as(state, caller, a.slug)
                    .await
                    .map(|status| {
                        json!({"deleted": true, "pending": status == axum::http::StatusCode::ACCEPTED})
                    }),
            ),
            Err(o) => o,
        },
        "api_call.test" => match parse_args::<TestArgs>(args) {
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
    let Ok(api_call_slug) = a.slug.parse() else {
        return ToolOutcome::error(format!("invalid api_call slug {:?}", a.slug));
    };
    match run_api_call_test(
        state,
        &endpoint_slug,
        &api_call_slug,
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
    fn no_descriptor_mentions_auth_provider() {
        for d in descriptors() {
            let text = d.to_string();
            assert!(
                !text.contains("auth_provider"),
                "tool {:?} must never expose auth_provider: {text}",
                d["name"]
            );
        }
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
