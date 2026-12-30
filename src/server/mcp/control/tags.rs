//! `tag.list` / `tag.create` / `tag.update` / `tag.delete` — the tag store (issue #53; changing it
//! is `admin`'s, reading every member's) — and `tag.assign`, the tags one object carries (whoever
//! may change the object; at once, never a draft). The same `server::api` caller functions as
//! `/api/tags` and `/api/object_tags`, so the rights are identical.

use std::collections::BTreeSet;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::model::TagKind;
use crate::server::api::object_tags;
use crate::server::api::tags::{self, TagBody, TagCreate};
use crate::server::error::ApiError;
use crate::server::identity::Caller;
use crate::server::state::AppState;

use super::ToolOutcome;
use super::schema::slug_schema;
use super::support::{LIST_RESULT, list_args, list_schema};
use super::support::{SlugArgs, outcome_of, parse_args};
use crate::server::api::list_page::Listed;
use crate::server::api::tags::TagView;

#[derive(Deserialize)]
struct UpdateArgs {
    slug: String,
    #[serde(flatten)]
    body: TagBody,
}

#[derive(Deserialize)]
struct AssignArgs {
    kind: String,
    key: String,
    tags: BTreeSet<String>,
}

fn fields() -> Value {
    json!({
        "name": {
            "type": ["string", "null"],
            "description": "Display name (default, and after null: the slug)."
        },
        "description": {"type": ["string", "null"]},
        "color": {
            "type": ["string", "null"],
            "description": "Background colour #rrggbb; null or empty: the default colour."
        }
    })
}

fn with(extra: &[(&str, Value)], required: &[&str]) -> Value {
    let mut props = fields();
    if let Some(map) = props.as_object_mut() {
        for (k, v) in extra {
            map.insert((*k).to_owned(), v.clone());
        }
    }
    json!({"type": "object", "properties": props, "required": required})
}

pub(super) fn descriptors() -> Vec<Value> {
    let kinds: Vec<&str> = TagKind::ALL.iter().map(|k| k.as_str()).collect();
    vec![
        json!({
            "name": "tag.list",
            "description": format!("List the tag store: {{slug, name, description, color}}. Tags are \
                labels for orientation in the UI only — they select nothing and are no part \
                of any definition.{LIST_RESULT}"),
            "inputSchema": list_schema(&TagView::SPEC)
        }),
        json!({
            "name": "tag.create",
            "description": "Create a tag in the store (admin only; applies at once).",
            "inputSchema": with(&[("slug", slug_schema("Tag"))], &["slug"])
        }),
        json!({
            "name": "tag.update",
            "description": "Change a tag's name, description or colour (admin only; its \
                slug stays). An omitted field keeps its value; null clears it.",
            "inputSchema": with(&[("slug", slug_schema("Tag"))], &["slug"])
        }),
        json!({
            "name": "tag.delete",
            "description": "Delete a tag (admin only). Nothing is blocked: every object \
                simply stops carrying it.",
            "inputSchema": {
                "type": "object",
                "properties": {"slug": slug_schema("Tag")},
                "required": ["slug"]
            }
        }),
        json!({
            "name": "tag.assign",
            "description": "Set the tags one object carries, replacing what it had (whoever \
                may change the object; applies at once, no draft). Slugs the store does not \
                hold are dropped. Answers the tags it now carries.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "kind": {"enum": kinds},
                    "key": {
                        "type": "string",
                        "description": "The object's slug; a runner's or a token's id; an \
                            installed plugin's name; a scope variable as space:NAME or \
                            personal:NAME (your own)."
                    },
                    "tags": {"type": "array", "items": {"type": "string"}}
                },
                "required": ["kind", "key", "tags"]
            }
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
        "tag.list" => match list_args(&TagView::SPEC, &args) {
            Ok(q) => outcome_of(tags::list_all(state, &q).await),
            Err(o) => o,
        },
        "tag.create" => match parse_args::<TagCreate>(args) {
            Ok(a) => outcome_of(tags::create_as(state, caller, a).await),
            Err(o) => o,
        },
        "tag.update" => match parse_args::<UpdateArgs>(args) {
            Ok(a) => outcome_of(tags::update_as(state, caller, &a.slug, a.body).await),
            Err(o) => o,
        },
        "tag.delete" => match parse_args::<SlugArgs>(args) {
            Ok(a) => outcome_of(
                tags::delete_as(state, caller, &a.slug)
                    .await
                    .map(|()| json!({"deleted": a.slug})),
            ),
            Err(o) => o,
        },
        "tag.assign" => match parse_args::<AssignArgs>(args) {
            Ok(a) => outcome_of(assign(state, caller, a).await),
            Err(o) => o,
        },
        _ => return None,
    })
}

async fn assign(
    state: &AppState,
    caller: &Caller,
    a: AssignArgs,
) -> Result<object_tags::Assigned, ApiError> {
    let kind: TagKind = a.kind.parse().map_err(ApiError::BadRequest)?;
    object_tags::assign_as(state, caller, kind, &a.key, &a.tags).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_descriptor_is_well_formed_and_names_every_kind() {
        let ds = descriptors();
        for d in &ds {
            assert!(d["name"].as_str().is_some_and(|n| n.starts_with("tag.")));
            assert_eq!(d["inputSchema"]["type"], json!("object"));
        }
        let assign = ds.iter().find(|d| d["name"] == "tag.assign").unwrap();
        let kinds = assign["inputSchema"]["properties"]["kind"]["enum"]
            .as_array()
            .unwrap();
        assert_eq!(kinds.len(), TagKind::ALL.len());
    }
}
