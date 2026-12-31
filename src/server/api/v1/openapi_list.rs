//! The OpenAPI pieces of a `/api/v1` list (issue #79): its query parameters, generated from the
//! list's own `ListSpec` so the document cannot drift from what the route accepts, and the
//! `{items, total, offset, limit}` envelope; and its facet values' operation (#80).

use serde_json::{Value, json};

use crate::server::api::list_facets::{TOP, open_facets};
use crate::server::api::list_query::{DEFAULT_LIMIT, ListSpec, MAX_LIMIT, Order};

fn query(name: &str, description: String, schema: Value) -> Value {
    json!({"name": name, "in": "query", "required": false,
        "description": description, "schema": schema})
}

/// The query parameters `spec` takes; a facet repeats per value (`?status=a&status=b`).
pub(super) fn parameters(spec: &ListSpec) -> Vec<Value> {
    let mut out = filters(spec);
    out.extend(window(spec));
    out
}

/// What filters the rows: `q`, `tag`/`tag_mode`, the facets.
fn filters(spec: &ListSpec) -> Vec<Value> {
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
    out
}

/// Sort and window.
fn window(spec: &ListSpec) -> Vec<Value> {
    let mut out = Vec::new();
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

/// `GET /facets/{list}/{field}` over `spec`: the `field` path parameter (its open-valued facets)
/// and the list's filters — its sort and window do not apply — answering `FacetValues`.
pub(super) fn facets_operation(spec: &ListSpec, operation_id: &str) -> Value {
    let mut parameters = vec![json!({
        "name": "field", "in": "path", "required": true,
        "description": "One of the list's open-valued facets.",
        "schema": {"type": "string", "enum": open_facets(spec)}
    })];
    parameters.extend(filters(spec));
    json!({"get": {
        "operationId": operation_id,
        "description": format!("The values `field` takes across the whole list the caller may \
            read, each with how many rows carry it (issue #80): every other filter applies, the \
            field's own is left out. The {TOP} most frequent values, ties by value; `truncated` \
            says more exist."),
        "parameters": parameters,
        "responses": {
            "200": ref_response("The facet's values.", "FacetValues"),
            "400": ref_response("Not an open-valued facet, or a malformed query.", "Error"),
            "401": ref_response("No valid bearer token.", "Error"),
            "404": ref_response("Not available to this token (a run token, say).", "Error")
        }
    }})
}

/// A response whose JSON body is the component schema `schema`.
pub(super) fn ref_response(description: &str, schema: &str) -> Value {
    json!({
        "description": description,
        "content": {"application/json": {"schema": {"$ref": format!("#/components/schemas/{schema}")}}}
    })
}

/// The facet values answer.
pub(super) fn facet_values_schema() -> Value {
    json!({
        "type": "object",
        "required": ["field", "values", "truncated"],
        "properties": {
            "field": {"type": "string"},
            "values": {"type": "array", "items": {
                "type": "object",
                "required": ["value", "count"],
                "properties": {
                    "value": {"type": "string"},
                    "count": {"type": "integer", "minimum": 1}
                }
            }},
            "truncated": {"type": "boolean", "description": "More values exist than `values` holds."}
        }
    })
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
    fn the_run_facets_take_the_filters_and_the_open_fields() {
        let op = facets_operation(&SPEC, "run_facet_values");
        let params = op["get"]["parameters"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let names: Vec<&str> = params.iter().filter_map(|p| p["name"].as_str()).collect();
        assert_eq!(
            names,
            ["field", "scope", "endpoint", "status", "outcome"],
            "no sort and no window: a count has neither"
        );
        assert_eq!(params[0]["in"], json!("path"));
        assert_eq!(params[0]["schema"]["enum"], json!(["endpoint"]));
        assert_eq!(
            op["get"]["responses"]["200"]["content"]["application/json"]["schema"]["$ref"],
            json!("#/components/schemas/FacetValues")
        );
        assert_eq!(
            facet_values_schema()["required"],
            json!(["field", "values", "truncated"])
        );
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
