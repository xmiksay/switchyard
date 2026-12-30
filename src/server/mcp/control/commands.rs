//! `command.list`/`get`/`create`/`update`/`delete`/`preview`/`test` (roadmap Fáze 12) — shell
//! lines a runner runs as one tool, over `server::api::commands{,_run}`'s caller functions: the
//! same rights, drafts and test-run rules as `/api` (a space write is a draft; a test of a
//! draft only for its approver/admin author; an approved space command takes approver/admin).

use serde::Deserialize;
use serde_json::{Value, json};

use crate::server::api::commands;
use crate::server::api::commands_run::{self, Tested};
use crate::server::api::dto::CommandCreate;
use crate::server::identity::Caller;
use crate::server::state::AppState;

use super::schema::{access_schema, slug_schema, with_slug};
use super::schema_exec::{
    command_params_schema, output_schema_schema, runner_schema, setup_schema, state_schema,
    vars_schema, wait_schema,
};
use super::support::{LIST_RESULT, list_args, list_schema};
use super::support::{SlugArgs, api_error_outcome, outcome_of, parse_args};
use super::{ToolOutcome, deleted, pending_run, wait_of};
use crate::server::api::dto::CommandView;
use crate::server::api::list_page::Listed;

fn pack_command_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "description": {
                "type": "string",
                "description": "What a calling model reads to decide whether to call the tool."
            },
            "script": {
                "type": "array",
                "items": {"type": "string"},
                "description": "Shell lines run in order as one `/bin/sh -e` script on a \
                    runner (never on the server). Params arrive only as environment variables \
                    (\"$name\"), never as text. The value is strict JSON written to \
                    \"$SY_RESULT\" (e.g. printf '\"ok\"' > \"$SY_RESULT\"); stdout and the exit \
                    code stay in the run's detail."
            },
            "params": command_params_schema(),
            "env": {
                "type": "object",
                "additionalProperties": {"type": "string"},
                "description": "Static environment. Not a secret: versioned and shown in every \
                    diff — a secret goes in `vars`."
            },
            "vars": vars_schema(),
            "runner": runner_schema(),
            "max_duration_ms": {"type": "integer", "description": "1000..86400000."},
            "queue_ttl_ms": {
                "type": "integer",
                "description": "How long a run waits for a runner before it is `expired`."
            },
            "max_output_bytes": {"type": "integer", "default": 65536},
            "setup": setup_schema(),
            "output_schema": output_schema_schema("command"),
            "state": state_schema(),
            "access": access_schema("command")
        },
        "required": ["script", "runner", "max_duration_ms", "queue_ttl_ms", "output_schema"]
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunArgs {
    slug: String,
    #[serde(default)]
    args: Option<Value>,
    #[serde(default)]
    wait_s: Option<u64>,
}

impl RunArgs {
    fn args(&self) -> Value {
        match &self.args {
            None | Some(Value::Null) => json!({}),
            Some(v) => v.clone(),
        }
    }
}

fn run_schema(with_wait: bool) -> Value {
    let mut s = json!({
        "type": "object",
        "properties": {
            "slug": slug_schema("command"),
            "args": {"type": "object", "description": "The command's params. Omitted: {}."}
        },
        "required": ["slug"]
    });
    if with_wait {
        s["properties"]["wait_s"] = wait_schema();
    }
    s
}

pub(super) fn descriptors() -> Vec<Value> {
    let create_schema = with_slug("command", pack_command_schema());
    let slug_only = json!({
        "type": "object",
        "properties": {"slug": slug_schema("command")},
        "required": ["slug"]
    });
    vec![
        json!({
            "name": "command.list",
            "description": format!("List the space's commands (a draft shows its pending version) and \
                your own personal ones.{LIST_RESULT}"),
            "inputSchema": list_schema(&<CommandView as Listed>::SPEC)
        }),
        json!({
            "name": "command.get",
            "description": "Get one command by slug.",
            "inputSchema": slug_only.clone()
        }),
        json!({
            "name": "command.create",
            "description": "Define a command: shell lines a runner runs as one tool (declared \
                `write` unless `access: read`; an endpoint with a `read` ceiling lists only a \
                `read` one). \
                Personal: saved at once, runs on your own runners. scope space: a draft an \
                approver approves in the UI. List it in an endpoint's items ({\"command\": \
                slug}) to expose it; check it with command.preview and command.test first.",
            "inputSchema": create_schema.clone()
        }),
        json!({
            "name": "command.update",
            "description": "Replace a command's definition (a space one: its draft). `scope` \
                is ignored.",
            "inputSchema": create_schema
        }),
        json!({
            "name": "command.delete",
            "description": "Delete a command (a space one: a deletion draft). Refused while an \
                endpoint or script still uses it.",
            "inputSchema": slug_only
        }),
        json!({
            "name": "command.preview",
            "description": "Render the arguments under the definition as shown (a draft if \
                any) without running anything: the shell's argv, the script, the environment \
                (every scope variable as ***) and the runner labels — or which param is wrong.",
            "inputSchema": run_schema(false)
        }),
        json!({
            "name": "command.test",
            "description": "Run the command for real on a runner (a test run) and return its \
                value, outcome and what the process did (exit code, masked output). Your \
                personal command: yours to test. A space command: approver/admin; its draft \
                only for the draft's author who is an approver/admin. Use this before \
                considering a command done.",
            "inputSchema": run_schema(true)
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
        "command.list" => match list_args(&<CommandView as Listed>::SPEC, &args) {
            Ok(q) => outcome_of(commands::list_visible(state, caller, &q).await),
            Err(o) => o,
        },
        "command.get" => match parse_args::<SlugArgs>(args) {
            Ok(a) => outcome_of(commands::get_visible(state, caller, &a.slug).await),
            Err(o) => o,
        },
        "command.create" => match parse_args::<CommandCreate>(args) {
            Ok(a) => outcome_of(commands::create_as(state, caller, a.scope, &a.slug, a.def).await),
            Err(o) => o,
        },
        "command.update" => match parse_args::<CommandCreate>(args) {
            Ok(a) => outcome_of(commands::update_as(state, caller, &a.slug, a.def).await),
            Err(o) => o,
        },
        "command.delete" => match parse_args::<SlugArgs>(args) {
            Ok(a) => outcome_of(
                commands::delete_as(state, caller, &a.slug)
                    .await
                    .map(deleted),
            ),
            Err(o) => o,
        },
        "command.preview" => match parse_args::<RunArgs>(args) {
            Ok(a) => outcome_of(commands_run::preview_as(state, caller, &a.slug, a.args()).await),
            Err(o) => o,
        },
        "command.test" => match parse_args::<RunArgs>(args) {
            Ok(a) => {
                let wait = wait_of(a.wait_s);
                match commands_run::test_as(state, caller, &a.slug, a.args(), Some(wait)).await {
                    Ok(Tested::Done(r)) => outcome_of(Ok(r)),
                    Ok(Tested::Pending(run_id)) => outcome_of(Ok(pending_run(run_id))),
                    Err(e) => api_error_outcome(e),
                }
            }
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
            assert!(
                d["name"]
                    .as_str()
                    .is_some_and(|n| n.starts_with("command."))
            );
            assert!(d["description"].as_str().is_some_and(|s| !s.is_empty()));
            assert_eq!(d["inputSchema"]["type"], "object");
        }
    }

    #[test]
    fn test_arguments_are_strict() {
        assert!(parse_args::<RunArgs>(json!({"slug": "x", "wait_s": 5})).is_ok());
        assert!(parse_args::<RunArgs>(json!({"slug": "x", "apply": true})).is_err());
    }
}
