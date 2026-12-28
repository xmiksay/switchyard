//! `var.list` (roadmap Fáze 12): the names of the scope variables a command or agent may name in
//! `vars` — the space's and your own personal ones — never a value. Setting a value is a signed-in
//! human's (`/api/vars`): there is no tool for it.

use serde_json::{Value, json};

use crate::server::api::vars;
use crate::server::identity::Caller;
use crate::server::state::AppState;

use super::ToolOutcome;
use super::support::outcome_of;

pub(super) fn descriptors() -> Vec<Value> {
    vec![json!({
        "name": "var.list",
        "description": "List the secret scope variables you may name in a command's or \
            agent's `vars`: the space's and your own personal ones, as {name, scope, \
            updated_at}. Values are never shown and cannot be set here — a human sets them in \
            the UI (Variables). A space definition reads only space variables, a personal one \
            only yours.",
        "inputSchema": {"type": "object", "properties": {}, "required": []}
    })]
}

pub(super) async fn dispatch(state: &AppState, caller: &Caller, name: &str) -> Option<ToolOutcome> {
    match name {
        "var.list" => Some(outcome_of(vars::list_visible(state, caller, None).await)),
        _ => None,
    }
}
