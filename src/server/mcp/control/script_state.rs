//! `state.list` / `state.get` / `state.set` / `state.delete` (issue #81): script state over the
//! control plane — the same `server::api::script_state` caller functions as `/api/state`, so
//! the rights are identical: the space's every member reads and `admin` writes, your personal
//! partition is yours alone, a draft layer is read by members and written by its draft's author
//! and `admin`. A `hash` entry's value is never shown.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::server::api::list_page::Listed;
use crate::server::api::script_state::{self, EntryAddr, StateSet, present};
use crate::server::api::script_state_views::StateKeyView;
use crate::server::identity::Caller;
use crate::server::state::AppState;

use super::ToolOutcome;
use super::support::{LIST_RESULT, list_args, list_schema, outcome_of, parse_args};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetArgs {
    #[serde(default)]
    partition: Option<String>,
    namespace: String,
    key: String,
    #[serde(default, deserialize_with = "present")]
    value: Option<Value>,
    #[serde(default)]
    hash: Option<String>,
    #[serde(default, deserialize_with = "present")]
    ttl_ms: Option<Option<i64>>,
    #[serde(default)]
    expected_version: Option<i64>,
}

const PARTITION: &str = "space (default), personal (your own) or draft:<version id> (a pending \
    version's draft layer).";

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
            "inputSchema": list_schema(&StateKeyView::SPEC)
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
                ("expected_version", json!({"type": "integer", "minimum": 0})),
            ])
        }),
        json!({
            "name": "state.delete",
            "description": "Delete one state entry (in a draft layer: hide it from the layer).",
            "inputSchema": address(&[])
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
        "state.list" => match list_args(&StateKeyView::SPEC, &args) {
            Ok(q) => outcome_of(script_state::list_as(state, caller, &q).await),
            Err(o) => o,
        },
        "state.get" => match parse_args::<EntryAddr>(args) {
            Ok(a) => outcome_of(script_state::get_as(state, caller, &a).await),
            Err(o) => o,
        },
        "state.set" => match parse_args::<SetArgs>(args) {
            Ok(s) => {
                let a = EntryAddr {
                    partition: s.partition,
                    namespace: s.namespace,
                    key: s.key,
                };
                let body = StateSet {
                    value: s.value,
                    hash: s.hash,
                    ttl_ms: s.ttl_ms,
                    expected_version: s.expected_version,
                };
                outcome_of(script_state::set_as(state, caller, &a, body).await)
            }
            Err(o) => o,
        },
        "state.delete" => match parse_args::<EntryAddr>(args) {
            Ok(a) => outcome_of(
                script_state::delete_as(state, caller, &a)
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
        assert_eq!(ds.len(), 4);
        for d in &ds {
            assert!(d["name"].as_str().is_some_and(|n| n.starts_with("state.")));
            assert_eq!(d["inputSchema"]["type"], json!("object"));
        }
        let list = &ds[0]["inputSchema"]["properties"];
        assert!(list.get("partition").is_some() && list.get("namespace").is_some());
        assert!(list.get("tag").is_none(), "state carries no tags");
    }
}
