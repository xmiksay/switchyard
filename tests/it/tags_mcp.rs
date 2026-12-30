//! Issue #53 over the MCP control plane: `tag.list` for every member, `tag.create` /
//! `tag.update` / `tag.delete` for `admin` alone, `tag.assign` with `/api`'s rights, and a list
//! row carrying its tags.

use crate::cp_world::{call, token};
use crate::nested_support;

use anyhow::Result;
use serde_json::json;

#[tokio::test]
async fn the_control_plane_manages_and_assigns_tags_with_api_rights() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    let (_, member) = token(&w, &["member"]).await?;
    let (_, admin) = token(&w, &["member", "admin"]).await?;

    let (err, _) = call(&w, &member, "tag.create", json!({"slug": "ops"})).await;
    assert!(err, "a member manages no tag");
    let (err, made) = call(
        &w,
        &admin,
        "tag.create",
        json!({"slug": "ops", "color": "#00AA00"}),
    )
    .await;
    assert!(!err, "{made}");
    assert_eq!(made["color"], json!("#00aa00"));
    let (err, list) = call(&w, &member, "tag.list", json!({})).await;
    assert!(!err);
    assert_eq!(list["items"][0]["slug"], json!("ops"));

    let script = json!({"slug": "m-script", "source": "1", "output_schema": {}});
    let (err, made) = call(&w, &member, "script.create", script).await;
    assert!(!err, "{made}");
    let assign = json!({"kind": "script", "key": "m-script", "tags": ["ops", "ghost"]});
    let (err, stranger) = call(&w, &admin, "tag.assign", assign.clone()).await;
    assert!(err, "admin tags no personal object: {stranger}");
    assert!(stranger.to_string().contains("not found"), "{stranger}");
    let (err, set) = call(&w, &member, "tag.assign", assign).await;
    assert!(!err, "{set}");
    assert_eq!(set, json!({"tags": ["ops"]}));
    let (_, scripts) = call(&w, &member, "script.list", json!({})).await;
    let row = scripts["items"]
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["slug"] == json!("m-script")))
        .cloned()
        .expect("listed");
    assert_eq!(row["tags"], json!(["ops"]));

    let (err, _) = call(&w, &member, "tag.delete", json!({"slug": "ops"})).await;
    assert!(err);
    let (err, upd) = call(
        &w,
        &admin,
        "tag.update",
        json!({"slug": "ops", "name": "Operations"}),
    )
    .await;
    assert!(!err, "{upd}");
    assert_eq!(upd["name"], json!("Operations"));
    assert_eq!(upd["color"], json!("#00aa00"), "an omitted field stays");
    let (err, upd) = call(
        &w,
        &admin,
        "tag.update",
        json!({"slug": "ops", "color": null}),
    )
    .await;
    assert!(!err, "{upd}");
    assert_eq!(
        (&upd["name"], &upd["color"]),
        (&json!("Operations"), &json!(null))
    );
    let (err, _) = call(&w, &admin, "tag.delete", json!({"slug": "ops"})).await;
    assert!(!err);
    let (_, got) = call(&w, &member, "script.get", json!({"slug": "m-script"})).await;
    assert_eq!(got["tags"], json!([]));
    w.db.teardown().await
}
