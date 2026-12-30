//! `instance.list` / `authorization.list` — read-only metadata (R2b/T12). Which instances exist and
//! over which service and origin, which authorizations exist and of what kind; never a
//! credential, and no tool here can create, change or delete either (I4, I5). Both are the
//! `/api` lists' caller functions (issue #64): the same rows — a space draft shows its pending
//! version — and the same filter, sort and paging.

use serde_json::{Value, json};

use crate::server::api::authorizations::{self, AuthorizationView};
use crate::server::api::instances::{self, InstanceView};
use crate::server::api::list_page::Listed;
use crate::server::identity::Caller;
use crate::server::state::AppState;

use super::ToolOutcome;
use super::support::{LIST_RESULT, list_args, list_schema, outcome_of};

pub(super) fn descriptors() -> Vec<Value> {
    vec![
        json!({
            "name": "instance.list",
            "description": format!("List the instances you can see: each is a service bound (by a human) \
                to an authorization. Name one in an endpoint's items or a script's instances \
                manifest; its methods are its service's api_calls. Read-only.{LIST_RESULT}"),
            "inputSchema": list_schema(&InstanceView::SPEC)
        }),
        json!({
            "name": "authorization.list",
            "description": format!("List the authorizations you can see — slug, kind (delegated, app, \
                token), status and expiry. Never a credential. Read-only: only a human creates \
                or binds one.{LIST_RESULT}"),
            "inputSchema": list_schema(&AuthorizationView::SPEC)
        }),
    ]
}

pub(super) async fn dispatch(
    state: &AppState,
    caller: &Caller,
    name: &str,
    args: &Value,
) -> Option<ToolOutcome> {
    Some(match name {
        "instance.list" => match list_args(&InstanceView::SPEC, args) {
            Ok(q) => outcome_of(instances::list_visible(state, caller, &q).await),
            Err(o) => o,
        },
        "authorization.list" => match list_args(&AuthorizationView::SPEC, args) {
            Ok(q) => outcome_of(authorizations::list_visible(state, caller, &q).await),
            Err(o) => o,
        },
        _ => return None,
    })
}
