//! `run.list`/`run.get` — the audit trail, so an agent can see what its own tools actually did.

use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::server::api::runs;
use crate::server::identity::Caller;
use crate::server::state::AppState;

use super::ToolOutcome;
use super::support::{LIST_RESULT, list_args, list_schema, outcome_of, parse_args};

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
            "description": format!("List the tool runs you may read (both real and api_call.test/\
                script.test runs), newest first — the audit trail for what your own tools \
                actually did. Filter by scope, endpoint slug, status (the lifecycle) and/or \
                outcome.{LIST_RESULT}"),
            "inputSchema": list_schema(&runs::SPEC)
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
    ]
}

pub(super) async fn dispatch(
    state: &AppState,
    caller: &Caller,
    name: &str,
    args: Value,
) -> Option<ToolOutcome> {
    Some(match name {
        "run.list" => match list_args(&runs::SPEC, &args) {
            Ok(q) => outcome_of(runs::list_visible(state, caller, &q).await),
            Err(o) => o,
        },
        "run.get" => match parse_args::<RunGetArgs>(args) {
            Ok(a) => outcome_of(
                runs::get_visible(state, caller, a.id, a.include_raw.unwrap_or(false)).await,
            ),
            Err(o) => o,
        },
        _ => return None,
    })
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
