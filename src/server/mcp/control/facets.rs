//! `list.facets` (#80) — an open-valued facet's values across a whole `*.list`, with counts: the
//! same caller function as `GET /api/facets/{list}/{field}` (`api::list_facets::values_as`),
//! over the lists this control plane has. Its other arguments are that list's own `*.list`
//! arguments; the facet's own filter is left out.

use serde_json::{Value, json};

use crate::server::api::list_facets::{Params, TOP, values_as};
use crate::server::identity::Caller;
use crate::server::state::AppState;

use super::ToolOutcome;
use super::support::outcome_of;

/// The control plane's lists with an open-valued facet, by their `/api` names, and its facets.
const LISTS: [(&str, &str); 5] = [
    ("agents", "agent.list: model"),
    ("api_calls", "api_call.list: service, method"),
    ("instances", "instance.list: service, authorization"),
    ("runs", "run.list: endpoint"),
    ("state", "state.list: namespace"),
];

pub(super) fn descriptors() -> Vec<Value> {
    let lists: Vec<&str> = LISTS.iter().map(|(l, _)| *l).collect();
    let fields: Vec<&str> = LISTS.iter().map(|(_, f)| *f).collect();
    vec![json!({
        "name": "list.facets",
        "description": format!("The values an open-valued facet takes across a whole list \
            you may read, each with how many rows carry it — to filter a *.list by a value its \
            first page does not show. `list` and `field` pick the facet ({}); every other \
            argument is that list's own *.list argument (q, tag, other facets, …), the facet's \
            own filter left out. Answers {{field, values: [{{value, count}}], truncated}}: the \
            {TOP} most frequent values, ties by value.", fields.join("; ")),
        "inputSchema": {
            "type": "object",
            "properties": {
                "list": {"enum": lists, "description": "The list, by its /api name."},
                "field": {"type": "string", "description": "One of the list's open-valued facets."}
            },
            "required": ["list", "field"],
            "additionalProperties": true
        }
    })]
}

pub(super) async fn dispatch(
    state: &AppState,
    caller: &Caller,
    name: &str,
    args: &Value,
) -> Option<ToolOutcome> {
    if name != "list.facets" {
        return None;
    }
    let text = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or_default();
    let (list, field) = (text("list"), text("field"));
    if !LISTS.iter().any(|(l, _)| *l == list) {
        let known: Vec<&str> = LISTS.iter().map(|(l, _)| *l).collect();
        return Some(ToolOutcome::error(format!(
            "invalid arguments: list {list:?}: expected one of {}",
            known.join("|")
        )));
    }
    let mut rest = args.clone();
    if let Some(o) = rest.as_object_mut() {
        o.remove("list");
        o.remove("field");
    }
    Some(outcome_of(
        values_as(state, caller, list, field, Params::Args(&rest)).await,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::api::list_facets;

    #[test]
    fn every_list_here_has_facet_values() {
        for (list, _) in LISTS {
            assert!(list_facets::LISTS.contains(&list), "{list}");
        }
        assert_eq!(descriptors()[0]["name"], json!("list.facets"));
    }
}
