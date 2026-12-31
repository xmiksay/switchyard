//! The OpenAPI pieces of a `/api/v1` list (issue #79): its query parameters, generated from the
//! list's own `ListSpec` so the document cannot drift from what the route accepts, and the
//! `{items, total, offset, limit}` envelope.

use serde_json::{Value, json};

use crate::server::api::list_query::{DEFAULT_LIMIT, ListSpec, MAX_LIMIT, Order};

/// The query parameters `spec` takes; a facet repeats per value (`?status=a&status=b`).
pub(super) fn parameters(spec: &ListSpec) -> Vec<Value> {
    let query = |name: &str, description: String, schema: Value| {
        json!({"name": name, "in": "query", "required": false,
            "description": description, "schema": schema})
    };
    let repeated = |values: Option<&[&str]>| match values {
        Some(v) => json!({"type": "array", "items": {"type": "string", "enum": v}}),
        None => json!({"type": "array", "items": {"type": "string"}}),
    };
    let mut out = Vec::new();
    if spec.text {
        out.push(query(
            "q",
            "Case-insensitive text; every whitespace-separated term must occur.".into(),
            json!({"type": "string"}),
        ));
    }
    if spec.tags {
        out.push(query(
            "tag",
            "Tag slugs, repeated; see `tag_mode`.".into(),
            repeated(None),
        ));
        out.push(query(
            "tag_mode",
            "`any` (default): carries one of the tags; `all`: carries every one.".into(),
            json!({"type": "string", "enum": ["any", "all"]}),
        ));
    }
    for f in spec.facets {
        out.push(query(
            f.key,
            format!("Filter by {}; repeated values are alternatives.", f.key),
            repeated(f.values),
        ));
    }
    let default_order = if spec.default_order == Order::Asc {
        "asc"
    } else {
        "desc"
    };
    out.push(query(
        "sort",
        format!("Default `{}`.", spec.default_sort),
        json!({"type": "string", "enum": spec.sorts}),
    ));
    out.push(query(
        "order",
        format!("Default `{default_order}`."),
        json!({"type": "string", "enum": ["asc", "desc"]}),
    ));
    out.push(query(
        "offset",
        "Rows to skip.".into(),
        json!({"type": "integer", "minimum": 0, "default": 0}),
    ));
    out.push(query(
        "limit",
        format!(
            "Rows per page; a larger value is clamped to {MAX_LIMIT} (the answer's `limit` says \
             so); 0 returns only `total`."
        ),
        json!({"type": "integer", "minimum": 0, "default": DEFAULT_LIMIT}),
    ));
    out
}

/// The list envelope over items of schema `item`.
pub(super) fn page_schema(item: &str) -> Value {
    json!({
        "type": "object",
        "required": ["items", "total", "offset", "limit"],
        "properties": {
            "items": {"type": "array", "items": {"$ref": format!("#/components/schemas/{item}")}},
            "total": {"type": "integer", "minimum": 0,
                "description": "Every row matching the filter that the caller may read."},
            "offset": {"type": "integer", "minimum": 0},
            "limit": {"type": "integer", "minimum": 0}
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::api::runs::SPEC;

    #[test]
    fn the_run_log_documents_exactly_what_its_spec_takes() {
        let params = parameters(&SPEC);
        let names: Vec<&str> = params.iter().filter_map(|p| p["name"].as_str()).collect();
        assert_eq!(
            names,
            [
                "scope", "endpoint", "status", "outcome", "sort", "order", "offset", "limit"
            ],
            "no q and no tag: the run log takes neither"
        );
        let status = &params[2]["schema"]["items"]["enum"];
        assert!(
            status
                .as_array()
                .is_some_and(|v| v.contains(&json!("dispatched")))
        );
        assert_eq!(params[3]["schema"]["items"]["enum"][0], json!("ok"));
        // A larger limit is clamped, not refused: no `maximum` a client would validate against.
        assert!(params[7]["schema"].get("maximum").is_none());
        let limit_doc = params[7]["description"].as_str().unwrap_or_default();
        assert!(
            limit_doc.contains(&format!("clamped to {MAX_LIMIT}")),
            "{limit_doc}"
        );
        assert!(params.iter().all(|p| p["in"] == json!("query")));
    }

    #[test]
    fn the_envelope_names_its_four_fields() {
        let page = page_schema("RunSummary");
        assert_eq!(
            page["required"],
            json!(["items", "total", "offset", "limit"])
        );
        assert_eq!(
            page["properties"]["items"]["items"]["$ref"],
            json!("#/components/schemas/RunSummary")
        );
    }
}
