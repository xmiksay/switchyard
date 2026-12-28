//! Shared `inputSchema` fragments of the packages that run on a runner (roadmap Fáze 12):
//! commands and agents — their params, runner selector, setup steps, state keys and the scope
//! variables they name. Split from `schema.rs` to keep it under the line cap.

use serde_json::{Value, json};

/// One entry of a command's or agent's `params` — the wire shape of a
/// [`crate::pack::PackCommandParam`]. Its value reaches the process as the variable of its name.
pub(super) fn command_param_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "name": {
                "type": "string",
                "description": "[A-Za-z_][A-Za-z0-9_]*, not reserved (PATH, HOME, SY_*, LD_*, \
                    ...). A command's process gets the value as this environment variable — \
                    never as text in the script; an agent's prompt template uses {{name}}."
            },
            "type": {"enum": ["string", "integer", "number", "boolean", "string_array"]},
            "required": {"type": "boolean", "default": false},
            "default": {"description": "Applied when the caller omits it."},
            "enum_values": {"type": "array", "description": "Allowed values."},
            "description": {"type": "string"},
            "pattern": {
                "type": "string",
                "description": "A regular expression every value must match in full (needed \
                    for a param used as a git ref or in a checkout URL)."
            }
        },
        "required": ["name", "type"]
    })
}

pub(super) fn command_params_schema() -> Value {
    json!({
        "type": "array",
        "description": "Typed parameters; they make the tool's inputSchema.",
        "items": command_param_schema()
    })
}

pub(super) fn runner_schema() -> Value {
    json!({
        "type": "object",
        "description": "Which runners may run it (mandatory): every label must be on the \
            runner — only runners of the definition's own scope (a personal definition runs on \
            your own runners). `image` (space only, so only a draft here) runs it in a k8s Job \
            of that image instead.",
        "properties": {
            "labels": {"type": "array", "items": {"type": "string"}},
            "image": {"type": "string"}
        }
    })
}

pub(super) fn vars_schema() -> Value {
    json!({
        "type": "array",
        "items": {"type": "string"},
        "description": "Secret scope variables the process receives, by name \
            ([A-Z_][A-Z0-9_]*; see var.list). Only names: a human sets the values (write-only) \
            in the definition's own scope; every value is masked as *** in all output. A \
            variable that is not set refuses the run (missing_var) before anything runs. A \
            name must not also be a param or an env variable. Not the param values an agent.test/\
            agent.preview run takes in its own `vars` object."
    })
}

pub(super) fn setup_schema() -> Value {
    json!({
        "type": "array",
        "description": "Steps run in the workspace before the main process, each an object \
            with one key: {\"checkout\": {url, ref, path, depth?, auth?, username?}} clones a \
            git ref (`ref` a name or {\"param\": \"<a param with a pattern>\"}; `url` https, \
            its path may hold {param} placeholders; `auth` an instance of the same scope with a \
            token/app authorization on the URL's origin — its token only reaches git) or \
            {\"run\": {script: [lines], cwd?, env?: {VAR: value}, vars?: [NAME], \
            max_duration_ms}}.",
        "items": {"type": "object"}
    })
}

pub(super) fn state_schema() -> Value {
    json!({
        "type": "object",
        "description": "State keys (`namespace/key`) the script reads (as SY_STATE_<NS>_<KEY> \
            variables) and writes (through \"$SY_STATE\", applied only when the run succeeds).",
        "properties": {
            "read": {"type": "array", "items": {"type": "string"}},
            "write": {"type": "array", "items": {"type": "string"}}
        }
    })
}

pub(super) fn output_schema_schema(what: &str) -> Value {
    json!({
        "type": ["object", "boolean"],
        "description": format!(
            "Mandatory JSON Schema of the {what}'s value; a value that does not conform fails \
             the run. `{{}}` accepts anything."
        )
    })
}

/// `wait_s` of a `*.test`: how long the call waits for the run before answering `pending`.
pub(super) fn wait_schema() -> Value {
    json!({
        "type": "integer",
        "minimum": 1,
        "maximum": super::MAX_WAIT_S,
        "default": super::DEFAULT_WAIT_S,
        "description": "Seconds to wait for the run's end. Still running then: the answer is \
            {run_id, pending: true} and the run goes on — read it with run.get."
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_fragment_is_a_typed_schema() {
        for s in [
            command_params_schema(),
            runner_schema(),
            vars_schema(),
            setup_schema(),
            state_schema(),
            wait_schema(),
        ] {
            assert!(s.get("type").is_some(), "{s}");
            assert!(s.get("description").is_some(), "{s}");
        }
        assert!(
            output_schema_schema("command")["description"]
                .as_str()
                .is_some_and(|d| d.contains("{}"))
        );
    }
}
