//! `endpoint.list`/`get`/`create`/`update`/`delete`/`plan` — an explicit list of items (whole
//! instances and scripts) exposed as tools at `/mcp/{slug}`, plus a write ceiling and a budget.
//!
//! An item names an instance only by slug: which authorization the instance uses (and so which
//! credential, I4) and which origin it is bound to (I5) are a human's choice in the UI — this
//! tool cannot create or change an instance, only list existing ones (`instance.list`).

use serde_json::{Value, json};

use crate::server::api::dto::EndpointCreate;
use crate::server::api::endpoints;
use crate::server::identity::Caller;
use crate::server::state::AppState;

use super::ToolOutcome;
use super::schema::{budgets_schema, slug_schema, with_slug};
use super::support::{LIST_RESULT, list_args, list_schema};
use super::support::{SlugArgs, outcome_of, parse_args};
use crate::server::api::dto::EndpointView;
use crate::server::api::list_page::Listed;

fn pack_endpoint_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "items": {
                "type": "array",
                "items": {
                    "type": "object",
                    "description": "{\"instance\": \"<slug>\"} (every method of the instance), \
                        {\"script\": \"<slug>\"}, {\"endpoint\": \"<slug>\"} (every tool of \
                        that endpoint within this ceiling too, under its aliases), {\"command\": \
                        \"<slug>\"} (a tool) or {\"skill\": \"<slug>\"} (an MCP prompt, not a \
                        tool). A script or command declared above the write ceiling is refused"
                },
                "description": "What this endpoint exposes, in order. Instances, scripts, \
                    commands and skills must be in the endpoint's own scope; a nested endpoint may also be a space \
                    one (its tools appear only while you may call it)."
            },
            "write_ceiling": {
                "enum": ["read", "write"],
                "default": "read",
                "description": "The highest access a tool may declare: an instance's methods \
                    above it are not tools here (and a script under this endpoint cannot call \
                    them either); a script or command declared above it is refused."
            },
            "budgets": budgets_schema(),
            "instructions": {
                "type": "string",
                "description": "Endpoint-specific addendum appended to the generic instructions \
                    a consuming agent sees on tools/list."
            },
            "enabled": {"type": "boolean", "default": true},
            "aliases": {
                "type": "object",
                "additionalProperties": {
                    "type": "object",
                    "description": "{\"method\": {\"instance\": \"<slug>\", \"method\": \
                        \"<api_call slug>\"}}, {\"script\": \"<slug>\"} or \
                        {\"endpoint_tool\": {\"endpoint\": \"<slug>\", \"tool\": \"<name>\"}} \
                        or {\"command\": \"<slug>\"} — renames that tool. Two items offering the same tool name need an alias."
                },
                "description": "Exposed tool name -> target. Omit to keep each method's or \
                    script's own slug as its tool name."
            }
        },
        "required": ["items"]
    })
}

pub(super) fn descriptors() -> Vec<Value> {
    let create_schema = with_slug("endpoint", pack_endpoint_schema());
    vec![
        json!({
            "name": "endpoint.list",
            "description": format!("List every endpoint you own.{LIST_RESULT}"),
            "inputSchema": list_schema(&<EndpointView as Listed>::SPEC)
        }),
        json!({
            "name": "endpoint.get",
            "description": "Get one endpoint's own stored definition by slug — its items, \
                budgets and aliases as written, not the resolved tool list (use endpoint.plan \
                for that).",
            "inputSchema": {
                "type": "object",
                "properties": {"slug": slug_schema("Endpoint")},
                "required": ["slug"]
            }
        }),
        json!({
            "name": "endpoint.create",
            "description": "Define a new endpoint: an explicit list of items served at \
                /mcp/{slug}: instances (every method a tool), scripts and commands (one tool \
                each), skills (MCP prompts) and nested endpoints (their tools). A personal endpoint takes effect at once; \
                a space one is a draft until a human approves it in Changes. Check it with \
                endpoint.plan afterwards to see the resolved tool list and reachable origins.",
            "inputSchema": create_schema.clone()
        }),
        json!({
            "name": "endpoint.update",
            "description": "Replace an existing endpoint's definition: at once for a personal \
                endpoint, as a draft awaiting approval for a space one.",
            "inputSchema": create_schema
        }),
        json!({
            "name": "endpoint.delete",
            "description": "Delete an endpoint. Cascades its own aliases and any service-token \
                grant naming it; other definitions it selected are untouched.",
            "inputSchema": {
                "type": "object",
                "properties": {"slug": slug_schema("Endpoint")},
                "required": ["slug"]
            }
        }),
        json!({
            "name": "endpoint.plan",
            "description": "Resolve an endpoint: the exact tool list a consumer of /mcp/{slug} \
                would see (with generated inputSchemas), plus the statically computed set of \
                origins any of its tools can reach. Use this to check the items expose what you \
                meant, and to see the whole reachable-origin surface at a \
                glance.",
            "inputSchema": {
                "type": "object",
                "properties": {"slug": slug_schema("Endpoint")},
                "required": ["slug"]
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
        "endpoint.list" => match list_args(&<EndpointView as Listed>::SPEC, &args) {
            Ok(q) => outcome_of(endpoints::list_visible(state, caller, &q).await),
            Err(o) => o,
        },
        "endpoint.get" => match parse_args::<SlugArgs>(args) {
            Ok(a) => outcome_of(endpoints::get_visible(state, caller, &a.slug).await),
            Err(o) => o,
        },
        "endpoint.create" => match parse_args::<EndpointCreate>(args) {
            Ok(a) => outcome_of(endpoints::create_as(state, caller, a.scope, a.slug, a.def).await),
            Err(o) => o,
        },
        "endpoint.update" => match parse_args::<EndpointCreate>(args) {
            Ok(a) => outcome_of(endpoints::update_as(state, caller, a.slug, a.def).await),
            Err(o) => o,
        },
        "endpoint.delete" => match parse_args::<SlugArgs>(args) {
            Ok(a) => outcome_of(
                endpoints::delete_as(state, caller, a.slug)
                    .await
                    .map(|status| {
                        json!({"deleted": true, "pending": status == axum::http::StatusCode::ACCEPTED})
                    }),
            ),
            Err(o) => o,
        },
        "endpoint.plan" => match parse_args::<SlugArgs>(args) {
            Ok(a) => outcome_of(endpoints::plan_visible(state, caller, &a.slug).await),
            Err(o) => o,
        },
        _ => return None,
    })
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
                "tool {:?} must never expose auth_providers: {text}",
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
