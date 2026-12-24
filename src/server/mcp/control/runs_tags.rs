//! `run.list`/`run.get` — the audit trail, so an agent can see what its own tools actually did —
//! and `tag.list`, the tag vocabulary an api_call's/script's own `tags` (labels only) draw
//! from. Grouped into one file: both are small, read-only, and neither needs the definition
//! CRUD/validation machinery the other resource files reuse from `server::api`.

use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::server::api::convert::parse_slug;
use crate::server::api::runs::{self, DEFAULT_LIMIT, MAX_LIMIT};
use crate::server::identity::Caller;
use crate::server::state::AppState;
use crate::store::RunFilter;

use super::ToolOutcome;
use super::support::{api_error_outcome, outcome_of, parse_args};

#[derive(Deserialize, Default)]
struct RunListArgs {
    endpoint: Option<String>,
    status: Option<String>,
    outcome: Option<String>,
    limit: Option<u64>,
    offset: Option<u64>,
}

#[derive(Deserialize)]
struct RunGetArgs {
    id: Uuid,
    /// Raw upstream bodies are opt-in here (issue #9).
    #[serde(default)]
    include_raw: Option<bool>,
}

pub(super) fn descriptors() -> Vec<Value> {
    vec![
        json!({
            "name": "run.list",
            "description": "List your own recent tool runs (both real and api_call.test/\
                script.test runs), newest last-page-offset first — the audit trail for what \
                your own tools actually did. Filter by endpoint slug, status (the lifecycle) and/or outcome.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "endpoint": {"type": "string", "description": "Filter to one endpoint slug."},
                    "status": {
                        "enum": ["queued", "running", "succeeded", "failed", "timed_out",
                            "cancelled", "interrupted", "expired"]
                    },
                    "outcome": {
                        "enum": ["ok", "partial", "error", "denied", "budget_exceeded", "timeout"]
                    },
                    "limit": {
                        "type": "integer",
                        "description": format!(
                            "Max rows returned; default {DEFAULT_LIMIT}, capped at {MAX_LIMIT}."
                        )
                    },
                    "offset": {"type": "integer"}
                },
                "required": []
            }
        }),
        json!({
            "name": "run.get",
            "description": "Full detail for one run by id: the compiled definition it ran from, \
                every upstream call it made (status code and size; raw response bodies with \
                include_raw), its child runs and its budget snapshot — everything run.list's \
                summary leaves out.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": {"type": "string", "description": "Run id (a UUID)."},
                    "include_raw": {
                        "type": "boolean",
                        "description": "Also return each call's raw upstream body (default false)."
                    }
                },
                "required": ["id"]
            }
        }),
        json!({
            "name": "tag.list",
            "description": "List the tag names in use by the api_calls and scripts you can \
                see — the labels an api_call's/script's own `tags` can be drawn from.",
            "inputSchema": {"type": "object", "properties": {}, "required": []}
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
        "run.list" => match parse_args::<RunListArgs>(args) {
            Ok(a) => list(state, caller, a).await,
            Err(o) => o,
        },
        "run.get" => match parse_args::<RunGetArgs>(args) {
            Ok(a) => outcome_of(
                runs::get_visible(state, caller, a.id, a.include_raw.unwrap_or(false)).await,
            ),
            Err(o) => o,
        },
        "tag.list" => outcome_of(crate::server::api::tags::list_visible(state, caller).await),
        _ => return None,
    })
}

async fn list(state: &AppState, caller: &Caller, a: RunListArgs) -> ToolOutcome {
    let endpoint_slug = match a.endpoint.as_deref().map(parse_slug).transpose() {
        Ok(s) => s,
        Err(e) => return ToolOutcome::error(format!("invalid endpoint: {e}")),
    };
    let status = match a.status.as_deref().map(runs::parse_status).transpose() {
        Ok(s) => s,
        Err(e) => return api_error_outcome(e),
    };
    let outcome = match a.outcome.as_deref().map(runs::parse_outcome).transpose() {
        Ok(s) => s,
        Err(e) => return api_error_outcome(e),
    };
    let filter = RunFilter {
        scope: None,
        endpoint_slug,
        status,
        outcome,
        limit: a.limit.unwrap_or(DEFAULT_LIMIT).min(MAX_LIMIT),
        offset: a.offset.unwrap_or(0),
    };
    outcome_of(runs::list_visible(state, caller, &filter).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_descriptor_has_a_name_description_and_input_schema() {
        for d in descriptors() {
            assert!(d["name"].as_str().is_some());
            assert!(d["description"].as_str().is_some_and(|s| !s.is_empty()));
            assert_eq!(d["inputSchema"]["type"], json!("object"));
        }
    }
}
