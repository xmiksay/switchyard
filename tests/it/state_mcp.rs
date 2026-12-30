//! Issue #81 over the MCP control plane: `state.list|get|set|delete` with `/api/state`'s rights —
//! the space's every member reads and `admin` writes, a personal partition is its owner's, a
//! partition the caller may not read is "not found" — and a `hash` entry's value never shown.

use crate::cp_world::{call, token};
use crate::nested_support;

use anyhow::Result;
use serde_json::json;

#[tokio::test]
async fn the_control_plane_browses_and_edits_state_with_api_rights() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    let (_, member) = token(&w, &["member"]).await?;
    let (_, admin) = token(&w, &["member", "admin"]).await?;
    let at = json!({"namespace": "ns", "key": "k"});
    let with = |extra: serde_json::Value| {
        let mut v = at.clone();
        if let (Some(m), Some(e)) = (v.as_object_mut(), extra.as_object()) {
            m.extend(e.clone());
        }
        v
    };

    let (err, refused) = call(&w, &member, "state.set", with(json!({"value": 1}))).await;
    assert!(err, "a member changes no space state: {refused}");
    assert!(refused.to_string().contains("admin"), "{refused}");
    let (err, set) = call(&w, &admin, "state.set", with(json!({"value": {"n": 1}}))).await;
    assert!(!err, "{set}");
    assert_eq!(set["value"], json!({"n": 1}));
    let (err, list) = call(&w, &member, "state.list", json!({"namespace": "ns"})).await;
    assert!(!err, "{list}");
    assert_eq!(list["total"], 1);
    assert!(list["items"][0].get("value").is_none());
    let (err, got) = call(&w, &member, "state.get", at.clone()).await;
    assert!(!err);
    assert_eq!(got["value"], json!({"n": 1}));

    // Personal: the member's own, invisible to the admin.
    let mine = json!({"partition": "personal", "namespace": "p", "key": "pin"});
    let mut hashed = mine.clone();
    hashed["hash"] = json!("mcp-secret-123");
    let (err, set) = call(&w, &member, "state.set", hashed).await;
    assert!(!err, "{set}");
    let (err, got) = call(&w, &member, "state.get", mine.clone()).await;
    assert!(!err);
    assert_eq!(got["mode"], "hash");
    assert!(!got.to_string().contains("mcp-secret") && got.get("value").is_none());
    let (err, other) = call(&w, &admin, "state.get", mine.clone()).await;
    assert!(err && other.to_string().contains("not found"), "{other}");
    let ghost = json!({"partition": format!("draft:{}", uuid::Uuid::new_v4()), "limit": 5});
    let (err, body) = call(&w, &member, "state.list", ghost).await;
    assert!(err && body.to_string().contains("not found"), "{body}");

    let (err, gone) = call(&w, &member, "state.delete", mine.clone()).await;
    assert!(!err);
    assert_eq!(gone, json!({"deleted": true}));
    let (err, _) = call(&w, &member, "state.delete", mine).await;
    assert!(err, "nothing left to delete");
    let (err, _) = call(&w, &member, "state.delete", at.clone()).await;
    assert!(err, "a member deletes no space state");
    let (err, _) = call(&w, &admin, "state.delete", at).await;
    assert!(!err);
    w.db.teardown().await
}
