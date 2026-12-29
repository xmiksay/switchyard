//! The one tagged `{kind, message, status, ...}` shape every failed call is described by —
//! a script's thrown `api()` exception, an `api_try`/`api_many` element's `error`, a run's
//! persisted `errors[]` and a `script.test` call's `error` all come from here, so none of those
//! surfaces can disagree about the same failure.
//!
//! `status` is always present: the upstream's HTTP status when a response came back, `null`
//! (`()` in a script) when the call was refused or failed before one did. Scripts run with
//! `set_fail_on_invalid_map_property`, so an optional key would make `e.status == 404` itself
//! throw for every non-HTTP failure.

use serde_json::{Value, json};

use crate::http::redact_message;

use super::budget::BudgetAxis;
use super::dispatch::DispatchError;
use super::partial::ItemOutcome;

/// The tagged error for `outcome` — `None` for `Ok`.
pub fn of_outcome(outcome: &ItemOutcome) -> Option<Value> {
    match outcome {
        ItemOutcome::Ok(_) => None,
        ItemOutcome::Failed(e) => Some(of_dispatch_error(e)),
        ItemOutcome::NotAttempted(axis) => Some(budget(*axis, false, None)),
        ItemOutcome::BudgetCut(axis, o) => Some(budget(
            *axis,
            true,
            o.pages.last().map(|p| p.status.as_u16()),
        )),
    }
}

/// Serializes a [`DispatchError`] — `kind` and any variant-specific fields come from its own
/// `#[serde(tag = "kind")]` derive. `message` is `redact_message`d because this object is
/// persisted in `runs.errors` and returned to scripts (I4); serialization falling back
/// to `{"kind": e.kind()}` (a nested field that does not serialize) loses only the details:
/// `kind`, `message` and `status` stay right.
pub fn of_dispatch_error(e: &DispatchError) -> Value {
    let mut obj = match e {
        DispatchError::Delegation { error } => serde_json::to_value(error),
        e => serde_json::to_value(e),
    }
    .unwrap_or_else(|_| json!({"kind": e.kind()}));
    if let Some(map) = obj.as_object_mut() {
        map.insert(
            "message".into(),
            Value::String(redact_message(&e.to_string())),
        );
        // `HttpStatus` already serialized its own `status`; a `response_not_json`/`projection`
        // failure still had a real response, whose status is on the attempt.
        if !map.contains_key("status") {
            let status = e
                .attempt()
                .and_then(|a| a.pages.last())
                .map(|p| p.status.as_u16());
            map.insert("status".into(), json!(status));
        }
    }
    obj
}

/// A refusal raised by the script bridge itself rather than by dispatch (e.g. an `api_many`
/// batch over the static cap) — same shape, no upstream involved.
pub fn refusal(kind: &str, message: &str) -> Value {
    json!({"kind": kind, "message": message, "status": null})
}

/// What a run of a script declared `read` gets for a write it names — a write command, a write
/// tool of an endpoint, any agent (issue #52, rule 3): the same `kind` as a method above the
/// endpoint's write ceiling ([`DispatchError::AboveDeclaredAccess`]).
pub fn read_only_refusal(what: &str) -> Value {
    refusal(
        "not_declared",
        &format!("{what} is a write; a script declared read may not call it"),
    )
}

/// `attempted` is `true` for [`ItemOutcome::BudgetCut`] (the request went out before the
/// post-hoc commit excluded it) and `false` for [`ItemOutcome::NotAttempted`] (refused before
/// any request in the batch was made).
fn budget(axis: BudgetAxis, attempted: bool, status: Option<u16>) -> Value {
    let message = if attempted {
        format!("budget exceeded: {}", axis.as_str())
    } else {
        format!("not attempted: budget exceeded ({})", axis.as_str())
    };
    json!({
        "kind": "budget_exceeded",
        "axis": axis.as_str(),
        "attempted": attempted,
        "message": message,
        "status": status,
    })
}

#[cfg(test)]
#[path = "error_object_leaves.rs"]
mod leaves;

#[cfg(test)]
#[path = "error_object_tests.rs"]
mod tests;
