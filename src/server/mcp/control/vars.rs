//! `var.list` (roadmap Fáze 12): the names of the scope variables a command or agent may name in
//! `vars` — the space's and your own personal ones — never a value. Setting a value is a signed-in
//! human's (`/api/vars`): there is no tool for it.

use serde_json::{Value, json};

use crate::server::api::list_page::Listed;
use crate::server::api::vars::{self, VarView};
use crate::server::identity::Caller;
use crate::server::state::AppState;

use super::ToolOutcome;
use super::support::{LIST_RESULT, list_args, list_schema, outcome_of};

pub(super) fn descriptors() -> Vec<Value> {
    vec![json!({
        "name": "var.list",
        "description": format!("List the secret scope variables you may name in a command's or \
            agent's `vars`: the space's and your own personal ones, as {{name, scope, \
            updated_at}}. Values are never shown and cannot be set here — a human sets them in \
            the UI (Variables). A space definition reads only space variables, a personal one \
            only yours.{LIST_RESULT}"),
        "inputSchema": list_schema(&VarView::SPEC)
    })]
}

pub(super) async fn dispatch(
    state: &AppState,
    caller: &Caller,
    name: &str,
    args: &Value,
) -> Option<ToolOutcome> {
    match name {
        "var.list" => Some(match list_args(&VarView::SPEC, args) {
            Ok(q) => outcome_of(vars::list_visible(state, caller, &q).await),
            Err(o) => o,
        }),
        _ => None,
    }
}
