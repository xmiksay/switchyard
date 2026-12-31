//! A memory file's `conflict` flag without merge markers (issue #65): a stale delete keeps the
//! newer file flagged, and a person's save of it — even unchanged — clears the flag and its Errors
//! item, whose message names the marker-less case; a merge past the per-file cap keeps only the
//! incoming side, flagged, the other in the change log.

use crate::memory_support::{changes, delete, live, md, put, space_agent};
use crate::nested_support::{self, World};

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};
use uuid::Uuid;

use switchyard::agent::memory::{MAX_MEMORY_BYTES, MemoryLimits};
use switchyard::model::{
    MemoryAuthor, MemoryChangeKind, MemoryEdit, MemoryWrite, MemoryWriteOutcome,
};

async fn as_(w: &World, method: Method, path: &str, body: Option<Value>) -> (StatusCode, Value) {
    w.json(method, path, None, Some(&w.admin_cookie), body)
        .await
}

fn run() -> MemoryAuthor {
    MemoryAuthor::Run(Uuid::new_v4())
}

#[tokio::test]
async fn a_persons_unchanged_save_clears_a_stale_deletes_flag() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    space_agent(&w.stores, w.admin_id, "mem", "raw").await?;
    let v = live("mem");
    let text = md("N", "newer");
    put(&w.stores, &v, "notes", None, &md("N", "one"), run()).await?;
    put(&w.stores, &v, "notes", Some(1), &text, run()).await?;
    delete(&w.stores, &v, "notes", Some(1), run()).await?;

    let errors = "/api/errors/state?kind=agent_memory";
    let (_, items) = as_(&w, Method::GET, errors, None).await;
    assert_eq!(items["total"], 1, "{items:?}");
    let message = items["items"][0]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("changed concurrently") && !message.contains("merge markers"),
        "{message}"
    );
    let (_, overview) = as_(&w, Method::GET, "/api/agents/mem/memory", None).await;
    let index = overview["index"].as_str().unwrap_or_default();
    assert!(
        index.contains("CONFLICT: changed concurrently, no markers"),
        "{index}"
    );

    let (status, saved) = as_(
        &w,
        Method::PUT,
        "/api/agents/mem/memory/files/notes",
        Some(json!({"content": text, "base_version": 3})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved:?}");
    assert_eq!(
        (saved["version"].clone(), saved["conflict"].clone()),
        (json!(4), json!(false)),
        "an identical save is an update that clears the flag"
    );
    assert_eq!(
        changes(&w.stores, &v).await?[0].kind,
        MemoryChangeKind::Update
    );
    let (_, items) = as_(&w, Method::GET, errors, None).await;
    assert_eq!(items["total"], 0, "{items:?}");
    // Unflagged, the same save again changes nothing.
    let (_, again) = as_(
        &w,
        Method::PUT,
        "/api/agents/mem/memory/files/notes",
        Some(json!({"content": text, "base_version": 4})),
    )
    .await;
    assert_eq!(again["version"], 4, "{again:?}");
    w.db.teardown().await
}

#[tokio::test]
async fn a_merge_past_the_file_cap_keeps_the_incoming_side_flagged() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    space_agent(&w.stores, w.admin_id, "mem", "raw").await?;
    let v = live("mem");
    let limits = MemoryLimits {
        max_files: 10,
        max_bytes: MAX_MEMORY_BYTES,
    };
    let big = |c: char| {
        md(
            "Big",
            &c.to_string().repeat((MAX_MEMORY_BYTES as usize) * 2 / 3),
        )
    };
    let write = |base: Option<i64>, content: String| MemoryWrite {
        file: "big".into(),
        base,
        edit: MemoryEdit::Put(content),
        by: run(),
    };
    let store = w.stores.memory();
    store.apply(&v, &write(None, big('a')), limits, &[]).await?;
    store
        .apply(&v, &write(Some(1), big('b')), limits, &[])
        .await?;
    let out = store
        .apply(&v, &write(Some(1), big('c')), limits, &[])
        .await?;
    assert_eq!(
        out,
        MemoryWriteOutcome::Stored {
            version: 3,
            conflict: true,
            content: None,
        },
        "both sides do not fit: the incoming one is stored as sent"
    );
    let file = store.get(&v, "big").await?.expect("the file");
    assert_eq!(file.content.as_deref(), Some(big('c').as_str()));
    assert!(file.conflict);
    assert!(file.bytes <= MAX_MEMORY_BYTES);
    let logged = &changes(&w.stores, &v).await?[0];
    assert_eq!(logged.kind, MemoryChangeKind::Conflict);
    let detail = store
        .change(&v, logged.id, false)
        .await?
        .expect("the change");
    assert_eq!(
        detail.before.as_deref(),
        Some(big('b').as_str()),
        "the replaced side"
    );
    w.db.teardown().await
}
