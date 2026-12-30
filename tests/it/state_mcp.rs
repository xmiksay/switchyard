//! Issue #81 over the MCP control plane: `state.list|get|set|ttl|delete` with `/api/state`'s
//! rights — the space's every member reads and `admin` writes, a personal partition is its
//! owner's, a partition the caller may not read is "not found", a draft layer is its author's —
//! audited as the token's owner — and a `hash` entry's value never shown, not even re-timed.

use crate::cp_world::{call, token};
use crate::nested_support;

use anyhow::{Context, Result};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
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

#[tokio::test]
async fn a_draft_layer_is_written_over_the_control_plane_by_its_author_only() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    let (author_id, author) = token(&w, &["member", "editor"]).await?;
    let (_, other) = token(&w, &["member", "editor"]).await?;
    let script = json!({"slug": "cp-draft", "scope": "space", "source": "1", "output_schema": {}});
    let (err, made) = call(&w, &author, "script.create", script).await;
    assert!(!err, "{made}");
    let row =
        w.db.conn
            .query_one(Statement::from_string(
                DatabaseBackend::Postgres,
                "SELECT id FROM versions WHERE slug = 'cp-draft' AND status = 'pending'",
            ))
            .await?
            .context("a pending version")?;
    let version: uuid::Uuid = row.try_get("", "id")?;
    let at = json!({"partition": format!("draft:{version}"), "namespace": "ns", "key": "k"});
    let mut set = at.clone();
    set["value"] = json!(1);

    let (err, refused) = call(&w, &other, "state.set", set.clone()).await;
    assert!(
        err && refused.to_string().contains("not found"),
        "another editor writes no one else's layer: {refused}"
    );
    let (err, written) = call(&w, &author, "state.set", set).await;
    assert!(!err, "{written}");
    assert_eq!(
        (written["value"].clone(), written["writable"].clone()),
        (json!(1), json!(true))
    );
    // Another member: the layer does not exist — read, list, re-time or delete.
    let (err, read) = call(&w, &other, "state.get", at.clone()).await;
    assert!(err && read.to_string().contains("not found"), "{read}");
    let listed = json!({"partition": at["partition"].clone()});
    let (err, list) = call(&w, &other, "state.list", listed.clone()).await;
    assert!(err && list.to_string().contains("not found"), "{list}");
    let mut retime = at.clone();
    retime["ttl_ms"] = json!(1000);
    let (err, _) = call(&w, &other, "state.ttl", retime).await;
    assert!(err, "nor re-times it");
    let (err, _) = call(&w, &other, "state.delete", at.clone()).await;
    assert!(err, "nor deletes from it");
    let (err, list) = call(&w, &author, "state.list", listed).await;
    assert!(!err && list["total"] == 1, "{list}");

    let actors =
        w.db.conn
            .query_all(Statement::from_string(
                DatabaseBackend::Postgres,
                "SELECT actor_id, layer FROM state_changes ORDER BY id",
            ))
            .await?;
    let actors: Vec<(uuid::Uuid, Option<uuid::Uuid>)> = actors
        .iter()
        .map(|r| Ok((r.try_get("", "actor_id")?, r.try_get("", "layer")?)))
        .collect::<Result<_>>()?;
    assert_eq!(actors, [(author_id, Some(version))]);
    w.db.teardown().await
}

#[tokio::test]
async fn a_hash_entry_is_re_timed_and_deleted_by_version_without_its_value() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    let (_, member) = token(&w, &["member"]).await?;
    let at = json!({"partition": "personal", "namespace": "p", "key": "pin"});
    let with = |extra: serde_json::Value| {
        let mut v = at.clone();
        if let (Some(m), Some(e)) = (v.as_object_mut(), extra.as_object()) {
            m.extend(e.clone());
        }
        v
    };
    let (err, set) = call(
        &w,
        &member,
        "state.set",
        with(json!({"hash": "ttl-secret-1"})),
    )
    .await;
    assert!(!err, "{set}");
    let first = set["version"].as_i64().context("a version")?;

    let (err, refused) = call(&w, &member, "state.ttl", at.clone()).await;
    assert!(
        err && refused.to_string().contains("ttl_ms"),
        "required: {refused}"
    );
    let (err, refused) = call(&w, &member, "state.ttl", with(json!({"ttl_ms": 0}))).await;
    assert!(err && refused.to_string().contains("ttl"), "{refused}");
    let stale = json!({"ttl_ms": 60_000, "expected_version": first + 1});
    let (err, refused) = call(&w, &member, "state.ttl", with(stale)).await;
    assert!(
        err && refused.to_string().contains("expected_version"),
        "{refused}"
    );
    let (err, timed) = call(&w, &member, "state.ttl", with(json!({"ttl_ms": 60_000}))).await;
    assert!(!err, "{timed}");
    assert_eq!(timed["mode"], "hash");
    assert!(timed["expires_at"].is_string(), "{timed}");
    assert!(timed.get("value").is_none() && !timed.to_string().contains("ttl-secret"));
    let second = timed["version"].as_i64().context("a version")?;
    assert!(second > first, "a re-time is a new version");
    let (err, untimed) = call(&w, &member, "state.ttl", with(json!({"ttl_ms": null}))).await;
    assert!(!err && untimed["expires_at"].is_null(), "{untimed}");
    let third = untimed["version"].as_i64().context("a version")?;

    let (err, refused) = call(
        &w,
        &member,
        "state.delete",
        with(json!({"expected_version": -1})),
    )
    .await;
    assert!(
        err && refused.to_string().contains("expected_version"),
        "{refused}"
    );
    let (err, refused) = call(
        &w,
        &member,
        "state.delete",
        with(json!({"expected_version": second})),
    )
    .await;
    assert!(
        err && refused.to_string().contains("changed"),
        "stale: {refused}"
    );
    let (err, got) = call(&w, &member, "state.get", at.clone()).await;
    assert!(!err, "a stale delete keeps the entry: {got}");
    let (err, gone) = call(
        &w,
        &member,
        "state.delete",
        with(json!({"expected_version": third})),
    )
    .await;
    assert!(!err && gone == json!({"deleted": true}), "{gone}");
    w.db.teardown().await
}
