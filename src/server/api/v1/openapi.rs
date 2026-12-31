//! `GET /api/v1/{endpoint}/openapi.json` — OpenAPI 3.1 for the tools the caller sees on the
//! endpoint, built from the same plan and the same `input_schema` as MCP `tools/list` (one source,
//! design §9). Written with `serde_json` (no generator dependency); keys are sorted like every
//! JSON this crate emits.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};

use crate::authz::Principal;
use crate::resolve::EndpointPlan;
use crate::server::api::runs;
use crate::server::mcp::describe_tool;
use crate::server::state::AppState;

use super::openapi_list;
use super::openapi_list::ref_response as response;

pub(super) async fn document(
    State(state): State<AppState>,
    Path(endpoint): Path<String>,
    headers: HeaderMap,
) -> Response {
    let caller = match super::bearer(&state, &headers).await {
        Ok(c) => c,
        Err(r) => return r.into_response(),
    };
    let plan = match super::callable_plan(&state, &caller, &endpoint).await {
        Ok(p) => p,
        Err(r) => return r.into_response(),
    };
    let doc = build(&plan, &caller.principal, &state.cfg.base_url);
    (StatusCode::OK, Json(doc)).into_response()
}

/// The document for `plan` as `who` sees it.
pub(crate) fn build(plan: &EndpointPlan, who: &Principal, base_url: &str) -> Value {
    let mut paths = Map::new();
    for tool in plan.visible_tools(who) {
        let path = format!("/{}/{}", plan.slug.as_str(), tool.name);
        paths.insert(
            path,
            json!({
                "post": {
                    "operationId": tool.name,
                    "summary": tool.name,
                    "description": describe_tool(plan, tool),
                    // The declared access (issue #52), as MCP's readOnlyHint has it.
                    "x-access": plan.target_access(&tool.target).as_str(),
                    "parameters": [wait_parameter()],
                    "requestBody": {
                        "required": false,
                        "content": {"application/json": {"schema": tool.input_schema}}
                    },
                    "responses": {
                        "200": response("The run ended (any outcome).", "RunResult"),
                        "202": accepted(),
                        "400": response("The arguments are not a JSON object.", "Error"),
                        "401": response("No valid bearer token.", "Error"),
                        "404": response("No such endpoint or tool, or not yours to call.", "Error")
                    }
                }
            }),
        );
    }
    paths.insert(
        "/runs".to_owned(),
        json!({"get": {
            "operationId": "list_runs",
            "description": "The runs the caller may read, newest first (issue #79). Visibility \
                applies before the filter and the page: `total` counts only readable runs.",
            "parameters": openapi_list::parameters(&runs::SPEC),
            "responses": {
                "200": response("One page of runs.", "RunPage"),
                "400": response("An unknown parameter or a value it does not take.", "Error"),
                "401": response("No valid bearer token.", "Error"),
                "404": response("Not available to this token (a run token, say).", "Error")
            }
        }}),
    );
    paths.insert(
        "/facets/runs/{field}".to_owned(),
        openapi_list::facets_operation(&runs::SPEC, "run_facet_values"),
    );
    paths.insert(
        "/runs/{id}".to_owned(),
        json!({"get": {
            "operationId": "get_run",
            "parameters": [id_parameter()],
            "responses": {
                "200": response("The run and its children.", "Run"),
                "404": response("No such run, or not yours to read.", "Error")
            }
        }}),
    );
    paths.insert(
        "/runs/{id}/events".to_owned(),
        json!({"get": {
            "operationId": "run_events",
            "description": "Server-sent events: `call`, `child` and finally `done`.",
            "parameters": [id_parameter()],
            "responses": {"200": {
                "description": "An event stream.",
                "content": {"text/event-stream": {"schema": {"type": "string"}}}
            }}
        }}),
    );
    paths.insert(
        "/runs/{id}/cancel".to_owned(),
        json!({"post": {
            "operationId": "cancel_run",
            "parameters": [id_parameter()],
            "responses": {
                "202": {"description": "The cancel was requested."},
                "403": response("Only the run's initiator or an admin cancels it.", "Error"),
                "404": response("No such run, or not yours to read.", "Error")
            }
        }}),
    );
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": format!("switchyard endpoint {}", plan.slug.as_str()),
            "version": plan.digest.chars().take(12).collect::<String>(),
            "description": plan.instructions,
        },
        "servers": [{"url": format!("{}/api/v1", base_url.trim_end_matches('/'))}],
        "security": [{"bearer": []}],
        "paths": paths,
        "components": {
            "securitySchemes": {"bearer": {"type": "http", "scheme": "bearer"}},
            "schemas": schemas()
        }
    })
}

fn accepted() -> Value {
    let mut r = response(
        "Still running after `wait`; poll `Location`.",
        "RunAccepted",
    );
    r["headers"] = json!({"Location": {"schema": {"type": "string"}}});
    r
}

fn wait_parameter() -> Value {
    json!({
        "name": "wait",
        "in": "query",
        "required": false,
        "description": "Seconds to wait for the run before answering 202 (default 30, capped by the server).",
        "schema": {"type": "integer", "minimum": 0}
    })
}

fn id_parameter() -> Value {
    json!({"name": "id", "in": "path", "required": true, "schema": {"type": "string", "format": "uuid"}})
}

fn schemas() -> Value {
    let status = json!({"enum": ["queued", "dispatched", "running", "succeeded", "failed", "timed_out", "cancelled", "interrupted", "expired"]});
    let outcome =
        json!({"enum": ["ok", "partial", "error", "denied", "budget_exceeded", "timeout", null]});
    json!({
        "RunSummary": {
            "type": "object",
            "required": ["run_id", "status", "tool", "started_at"],
            "properties": {
                "run_id": {"type": "string", "format": "uuid"},
                "endpoint": {"type": ["string", "null"]},
                "tool": {"type": "string"},
                "status": status,
                "outcome": outcome,
                "parent_run_id": {"type": ["string", "null"]},
                "started_at": {"type": "string", "format": "date-time"},
                "finished_at": {"type": ["string", "null"]}
            }
        },
        "RunPage": openapi_list::page_schema("RunSummary"),
        "FacetValues": openapi_list::facet_values_schema(),
        "RunResult": {
            "type": "object",
            "required": ["run_id", "status"],
            "properties": {
                "run_id": {"type": "string", "format": "uuid"},
                "status": status,
                "outcome": outcome,
                "value": {},
                "error": {"type": ["string", "null"]}
            }
        },
        "RunAccepted": {
            "type": "object",
            "required": ["run_id", "status"],
            "properties": {
                "run_id": {"type": "string", "format": "uuid"},
                "status": {"const": "running"}
            }
        },
        "Run": {
            "type": "object",
            "properties": {
                "run_id": {"type": "string", "format": "uuid"},
                "endpoint": {"type": ["string", "null"]},
                "tool": {"type": "string"},
                "status": status,
                "outcome": outcome,
                "parent_run_id": {"type": ["string", "null"]},
                "children": {"type": "array", "items": {"type": "object"}},
                "started_at": {"type": "string", "format": "date-time"},
                "finished_at": {"type": ["string", "null"]},
                "value": {},
                "errors": {}
            }
        },
        "Error": {
            "type": "object",
            "required": ["error"],
            "properties": {"error": {"type": "string"}, "message": {"type": "string"}}
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_visible_tool_is_a_post_path_with_the_mcp_input_schema() {
        let mut plan = EndpointPlan::for_tests("ep", vec![], vec![]);
        plan.tools.push(crate::resolve::plan::PlannedTool {
            name: "get-item".to_owned(),
            input_schema: json!({"type": "object", "properties": {"id": {"type": "string"}}}),
            target: crate::resolve::plan::ToolTarget::Script("s".parse().unwrap()),
            budgets: Default::default(),
            gate: Default::default(),
        });
        plan.tools.push(crate::resolve::plan::PlannedTool {
            name: "hidden".to_owned(),
            input_schema: json!({"type": "object"}),
            target: crate::resolve::plan::ToolTarget::Script("h".parse().unwrap()),
            budgets: Default::default(),
            gate: ["b".parse().unwrap()].into(),
        });
        let who = Principal::user(
            uuid::Uuid::nil(),
            Default::default(),
            crate::authz::EndpointGrants::All,
        );
        let doc = build(&plan, &who, "https://sy.example.com/");
        assert_eq!(doc["openapi"], json!("3.1.0"));
        assert_eq!(
            doc["servers"][0]["url"],
            json!("https://sy.example.com/api/v1")
        );
        let op = &doc["paths"]["/ep/get-item"]["post"];
        assert_eq!(
            op["requestBody"]["content"]["application/json"]["schema"], plan.tools[0].input_schema,
            "one source with MCP tools/list"
        );
        assert!(
            doc["paths"].get("/ep/hidden").is_none(),
            "a gated tool is not listed"
        );
        assert!(doc["paths"].get("/runs/{id}").is_some());
        let list = &doc["paths"]["/runs"]["get"];
        assert!(list["parameters"].as_array().is_some_and(|p| !p.is_empty()));
        assert!(list["responses"].get("404").is_some());
        let facets = &doc["paths"]["/facets/runs/{field}"]["get"];
        assert_eq!(facets["operationId"], json!("run_facet_values"));
        assert!(
            doc["components"]["schemas"].get("FacetValues").is_some(),
            "the facet answer's schema is defined"
        );
        for schema in ["Run", "RunSummary"] {
            let endpoint = &doc["components"]["schemas"][schema]["properties"]["endpoint"];
            assert_eq!(endpoint["type"], json!(["string", "null"]), "{schema}");
        }
        assert_eq!(
            doc["components"]["schemas"]["RunPage"]["properties"]["items"]["items"]["$ref"],
            json!("#/components/schemas/RunSummary")
        );
        // serde_json without preserve_order: keys come out sorted.
        let keys: Vec<&String> = doc.as_object().unwrap().keys().collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted);
    }
}
