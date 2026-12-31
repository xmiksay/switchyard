//! Who reads and who changes an agent's memory (issue #65), over `/api` and the MCP control
//! plane: read and write claims, `/api/memory/unread` scoped to what the caller may write, a
//! personal agent its owner's alone (not an admin's), a draft layer its author's and admin's.

use crate::cp_world::{call, token};
use crate::memory_support::{live, md, pending_version, put, space_agent, spec};
use crate::nested_support::{self, World};

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};
use uuid::Uuid;

use switchyard::model::MemoryAuthor;

async fn as_(
    w: &World,
    cookie: &str,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    w.json(method, path, None, Some(cookie), body).await
}

fn run() -> MemoryAuthor {
    MemoryAuthor::Run(Uuid::new_v4())
}

#[tokio::test]
async fn reading_writing_and_layers_follow_the_claims() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    space_agent(&w.stores, w.admin_id, "mem", "raw").await?;
    put(&w.stores, &live("mem"), "notes", None, &md("N", "x"), run()).await?;
    let (_, nobody) = w
        .cookie(&["member", "agent.mem.call", "editor", "approver"])
        .await?;
    let (_, reader) = w.cookie(&["member", "agent.mem.read"]).await?;
    let (_, writer) = w.cookie(&["member", "agent.mem.write"]).await?;
    let base = "/api/agents/mem/memory";
    let file = format!("{base}/files/notes");
    let put_body = Some(json!({"content": md("N", "y"), "base_version": 1}));

    assert_eq!(
        as_(&w, &nobody, Method::GET, base, None).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        as_(&w, &nobody, Method::PUT, &file, put_body.clone())
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let (status, seen) = as_(&w, &reader, Method::GET, base, None).await;
    assert_eq!(
        (status, seen["can_write"].clone()),
        (StatusCode::OK, json!(false))
    );
    assert_eq!(
        as_(&w, &reader, Method::PUT, &file, put_body.clone())
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let ack = Some(json!({"through_id": 1_000_000}));
    assert_eq!(
        as_(
            &w,
            &reader,
            Method::POST,
            &format!("{base}/changes/ack"),
            ack.clone()
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (_, none) = as_(&w, &reader, Method::GET, "/api/memory/unread", None).await;
    assert_eq!(
        none["agents"],
        json!([]),
        "unread lists only what the caller may write"
    );
    let (_, mine) = as_(&w, &writer, Method::GET, "/api/memory/unread", None).await;
    assert_eq!(mine["total"], 1);
    assert_eq!(
        as_(&w, &writer, Method::PUT, &file, put_body).await.0,
        StatusCode::OK
    );

    // A personal agent: its owner's alone, not even an admin's.
    let (_, owner) = w.cookie(&["member"]).await?;
    let mut body = serde_json::to_value(spec("raw"))?;
    body["slug"] = json!("own");
    body["scope"] = json!("personal");
    let (status, made) = as_(&w, &owner, Method::POST, "/api/agents", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{made:?}");
    let own = "/api/agents/own/memory";
    assert_eq!(
        as_(&w, &owner, Method::GET, own, None).await.0,
        StatusCode::OK
    );
    let made = as_(
        &w,
        &owner,
        Method::PUT,
        &format!("{own}/files/p"),
        Some(json!({"content": md("P", "")})),
    )
    .await;
    assert_eq!(made.0, StatusCode::OK, "{made:?}");
    assert_eq!(
        as_(&w, &w.admin_cookie, Method::GET, own, None).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        as_(&w, &writer, Method::GET, own, None).await.0,
        StatusCode::NOT_FOUND
    );

    // A draft layer: its author's (here the admin's) and admin's, never a claim holder's.
    let mut changed = serde_json::to_value(spec("raw"))?;
    changed["description"] = json!("draft");
    let (status, _) = as_(
        &w,
        &w.admin_cookie,
        Method::PUT,
        "/api/agents/mem",
        Some(changed),
    )
    .await;
    assert!(status.is_success());
    let layer = pending_version(&w.db.conn, "agent", "mem").await?;
    let at = format!("{base}?layer={layer}");
    let (status, seen) = as_(&w, &w.admin_cookie, Method::GET, &at, None).await;
    assert_eq!(
        (status, seen["layer"].clone(), seen["can_write"].clone()),
        (StatusCode::OK, json!(layer), json!(false))
    );
    assert_eq!(
        as_(&w, &writer, Method::GET, &at, None).await.0,
        StatusCode::NOT_FOUND
    );
    let ghost = format!("{base}?layer={}", Uuid::new_v4());
    assert_eq!(
        as_(&w, &w.admin_cookie, Method::GET, &ghost, None).await.0,
        StatusCode::NOT_FOUND
    );
    w.db.teardown().await
}

#[tokio::test]
async fn the_control_plane_reads_memory_with_the_same_rights() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    space_agent(&w.stores, w.admin_id, "mem", "raw").await?;
    put(
        &w.stores,
        &live("mem"),
        "notes",
        None,
        &md("Deploy order", "migrate first"),
        run(),
    )
    .await?;
    let (_, reader) = token(&w, &["member", "agent.mem.read"]).await?;
    let (_, member) = token(&w, &["member"]).await?;

    let (err, list) = call(&w, &reader, "agent.memory.list", json!({"agent": "mem"})).await;
    assert!(!err, "{list}");
    assert_eq!(list["files"][0]["h1"], "Deploy order");
    assert!(list["files"][0].get("content").is_none(), "{list}");
    assert!(
        list["index"]
            .as_str()
            .unwrap_or_default()
            .contains("notes.md — Deploy order")
    );
    let (err, got) = call(
        &w,
        &reader,
        "agent.memory.get",
        json!({"agent": "mem", "file": "notes"}),
    )
    .await;
    assert!(!err, "{got}");
    assert_eq!(got["content"], json!(md("Deploy order", "migrate first")));
    let (err, refused) = call(&w, &member, "agent.memory.list", json!({"agent": "mem"})).await;
    assert!(
        err && refused.to_string().contains("not found"),
        "{refused}"
    );
    let (err, missing) = call(&w, &reader, "agent.memory.list", json!({"agent": "nope"})).await;
    assert!(
        err && missing.to_string().contains("not found"),
        "{missing}"
    );
    w.db.teardown().await
}

#[tokio::test]
async fn a_drafts_author_reads_its_layer_with_the_drafts_limits() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    space_agent(&w.stores, w.admin_id, "mem", "raw").await?;
    // An editor with no claim on the agent: the live memory is not theirs to read …
    let (_, editor) = w.cookie(&["member", "editor"]).await?;
    let base = "/api/agents/mem/memory";
    assert_eq!(
        as_(&w, &editor, Method::GET, base, None).await.0,
        StatusCode::NOT_FOUND
    );
    // … but their draft's layer is, with the draft's limits, not the live ones.
    let mut changed = serde_json::to_value(spec("raw"))?;
    changed["memory"] = json!({"max_files": 3, "max_bytes": 2048});
    let (status, made) = as_(&w, &editor, Method::PUT, "/api/agents/mem", Some(changed)).await;
    assert!(status.is_success(), "{made:?}");
    let layer = pending_version(&w.db.conn, "agent", "mem").await?;
    let at = format!("{base}?layer={layer}");
    let (status, seen) = as_(&w, &editor, Method::GET, &at, None).await;
    assert_eq!(status, StatusCode::OK, "{seen:?}");
    assert_eq!(
        seen["limits"],
        json!({"max_files": 3, "max_bytes": 2048}),
        "{seen:?}"
    );
    let (_, live_view) = as_(&w, &w.admin_cookie, Method::GET, base, None).await;
    assert_ne!(live_view["limits"], seen["limits"], "{live_view:?}");
    // Another claim-less member is not its author.
    let (_, other) = w.cookie(&["member", "editor"]).await?;
    assert_eq!(
        as_(&w, &other, Method::GET, &at, None).await.0,
        StatusCode::NOT_FOUND
    );
    w.db.teardown().await
}
