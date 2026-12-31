//! `state.list` / `state.get` / `state.set` / `state.ttl` / `state.delete` (issue #81): script
//! state over the control plane — the same `server::api::script_state` caller functions as
//! `/api/state`, so the rights are identical: the space's every member reads and `admin` writes,
//! your personal partition is yours alone, a draft layer is its draft's author's and `admin`'s.
//! A `hash` entry's value is never shown. A tool takes the HTTP route's own argument types (the
//! address plus the body, [`addressed`]), so both refuse the same.

use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::server::api::list_page::Listed;
use crate::server::api::script_state::{
    self, BLANK_PARTITION, EntryAddr, StateDelete, StateRetime, StateSet, blank_in_args,
};
use crate::server::api::script_state_views::StateKeyView;
use crate::server::identity::Caller;
use crate::server::state::AppState;

use super::ToolOutcome;
use super::support::{LIST_RESULT, list_args, list_schema, outcome_of, parse_args};

/// A tool's arguments as the HTTP route takes them: the address (`partition`, `namespace`,
/// `key` — the query string there) and the rest as the body type `B`, each as strict as on HTTP.
fn addressed<B: DeserializeOwned>(args: Value) -> Result<(EntryAddr, B), ToolOutcome> {
    let Value::Object(mut rest) = args else {
        return Err(ToolOutcome::error("invalid arguments: expected an object"));
    };
    let mut addr = serde_json::Map::new();
    for k in ["partition", "namespace", "key"] {
        if let Some(v) = rest.remove(k) {
            addr.insert(k.to_owned(), v);
        }
    }
    Ok((
        parse_args(Value::Object(addr))?,
        parse_args(Value::Object(rest))?,
    ))
}

const PARTITION: &str = "space (the default when omitted; never empty or null), personal \
    (your own) or draft:<version id> (a pending version's draft layer).";

fn list_input() -> Value {
    let mut schema = list_schema(&StateKeyView::SPEC);
    // One partition per listing: no alternatives, unlike a facet.
    schema["properties"]["partition"] = json!({"type": "string", "description": PARTITION});
    schema
}

/// `expected_version` of a tool acting on an entry that exists (`state.ttl`, `state.delete`).
fn expected_version(what: &str) -> Value {
    json!({"type": "integer", "minimum": 1, "description": format!(
        "Compare-and-{what}: only if the entry's version is this.")})
}

fn ttl_input() -> Value {
    let mut schema = address(&[
        ("ttl_ms", json!({"type": ["integer", "null"], "minimum": 1})),
        ("expected_version", expected_version("re-time")),
    ]);
    schema["required"] = json!(["namespace", "key", "ttl_ms"]);
    schema
}

fn address(extra: &[(&str, Value)]) -> Value {
    let mut props = serde_json::Map::new();
    props.insert(
        "partition".into(),
        json!({"type": "string", "description": PARTITION}),
    );
    props.insert("namespace".into(), json!({"type": "string"}));
    props.insert("key".into(), json!({"type": "string"}));
    for (k, v) in extra {
        props.insert((*k).to_owned(), v.clone());
    }
    json!({"type": "object", "properties": props, "required": ["namespace", "key"]})
}

pub(super) fn descriptors() -> Vec<Value> {
    vec![
        json!({
            "name": "state.list",
            "description": format!("List the keys scripts stored in one state partition \
                (`partition`: {PARTITION}) as {{namespace, key, mode, version, expires_at, \
                updated_at, inherited}} — no values. `inherited`: a draft layer's read-through \
                entry of the space.{LIST_RESULT}"),
            "inputSchema": list_input()
        }),
        json!({
            "name": "state.get",
            "description": "Read one state entry with its value. A hash entry (mode `hash`) \
                never shows its value — only a script's state_compare checks it.",
            "inputSchema": address(&[])
        }),
        json!({
            "name": "state.set",
            "description": "Write one state entry: `value` (any JSON) or `hash` (a plaintext \
                stored only as its argon2id hash). `ttl_ms`: absent keeps the entry's expiry, \
                null removes it. `expected_version` makes it a compare-and-swap (0: only if \
                absent). Every write gets a new version, so a running script's state_cas on \
                the old one fails. The space's state is admin's; a draft layer its author's \
                and admin's.",
            "inputSchema": address(&[
                ("value", json!({"description": "The JSON value (mode `value`)."})),
                ("hash", json!({"type": "string", "description": "The plaintext to hash (mode `hash`)."})),
                ("ttl_ms", json!({"type": ["integer", "null"], "minimum": 1})),
                ("expected_version", json!({"type": "integer", "minimum": 0, "description":
                    "Compare-and-swap: only if the entry's version is this (0: only if absent)."})),
            ])
        }),
        json!({
            "name": "state.ttl",
            "description": "Change one entry's expiry without touching its value — also a \
                `hash` entry's, whose value is never shown. `ttl_ms` is required: null removes \
                the expiry. `expected_version` (the entry's version, ≥ 1) makes it a \
                compare-and-re-time. The entry gets a new version.",
            "inputSchema": ttl_input()
        }),
        json!({
            "name": "state.delete",
            "description": "Delete one state entry (in a draft layer: hide it from the layer).",
            "inputSchema": address(&[("expected_version", expected_version("delete"))])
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
        // The list contract skips a null or empty value, which would read the space.
        "state.list" if blank_in_args(&args) => {
            ToolOutcome::error(format!("invalid arguments: {BLANK_PARTITION}"))
        }
        "state.list" => match list_args(&StateKeyView::SPEC, &args) {
            Ok(q) => outcome_of(script_state::list_as(state, caller, &q).await),
            Err(o) => o,
        },
        "state.get" => match parse_args::<EntryAddr>(args) {
            Ok(a) => outcome_of(script_state::get_as(state, caller, &a).await),
            Err(o) => o,
        },
        "state.set" => match addressed::<StateSet>(args) {
            Ok((a, body)) => outcome_of(script_state::set_as(state, caller, &a, body).await),
            Err(o) => o,
        },
        "state.ttl" => match addressed::<StateRetime>(args) {
            Ok((a, body)) => outcome_of(script_state::retime_as(state, caller, &a, body).await),
            Err(o) => o,
        },
        "state.delete" => match parse_args::<StateDelete>(args) {
            Ok(d) => outcome_of(
                script_state::delete_as(state, caller, &d)
                    .await
                    .map(|()| json!({"deleted": true})),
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
    fn descriptors_are_well_formed() {
        let ds = descriptors();
        assert_eq!(ds.len(), 5);
        for d in &ds {
            assert!(d["name"].as_str().is_some_and(|n| n.starts_with("state.")));
            assert_eq!(d["inputSchema"]["type"], json!("object"));
        }
        let list = &ds[0]["inputSchema"]["properties"];
        assert!(list.get("partition").is_some() && list.get("namespace").is_some());
        assert!(list.get("tag").is_none(), "state carries no tags");
        assert_eq!(
            list["partition"]["type"],
            json!("string"),
            "one partition, no array"
        );
        let ttl = ds.iter().find(|d| d["name"] == "state.ttl").unwrap();
        assert_eq!(
            ttl["inputSchema"]["required"],
            json!(["namespace", "key", "ttl_ms"])
        );
        let floor = |tool: &str| {
            let d = ds.iter().find(|d| d["name"] == tool);
            d.map(|d| d["inputSchema"]["properties"]["expected_version"]["minimum"].clone())
        };
        assert_eq!(floor("state.set"), Some(json!(0)), "0: create only");
        assert_eq!(floor("state.ttl"), Some(json!(1)));
        assert_eq!(floor("state.delete"), Some(json!(1)));
        let text = serde_json::to_string(&ds).unwrap_or_default();
        assert!(!text.contains("  "), "no run of spaces in a description");
    }
}
