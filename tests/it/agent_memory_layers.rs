//! A draft's memory layer (issue #65): a draft run reads the live files through it and writes
//! only to it (a tombstone hides a live file), its changes are never unread, and it goes with
//! every decision about its draft, a takeover by another author and the author's deletion — after
//! which a write to it is refused `layer_gone`.

use crate::api_support::{self, Harness, admin, with_cookie};
use crate::memory_support::{delete, layer_rows, live, md, pending_version, put, spec, version};
use crate::state_api_layers::decide;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::json;
use uuid::Uuid;

use switchyard::agent::memory::MemoryRefusal;
use switchyard::model::{DraftLayer, MemoryAuthor, MemoryView, MemoryWriteOutcome, Scope};
use switchyard::store::StoreError;

use crate::nested_support::slug;

/// Drafts space agent `name` as `cookie`'s user; its draft's memory layer.
async fn draft(h: &Harness, cookie: &str, author: Uuid, name: &str) -> Result<MemoryView> {
    let mut body = serde_json::to_value(spec("raw"))?;
    body["slug"] = json!(name);
    body["scope"] = json!("space");
    let (status, made) = with_cookie(h, cookie, Method::POST, "/api/agents", Some(body)).await;
    anyhow::ensure!(status.is_success(), "drafting {name}: {made:?}");
    let version = pending_version(&h.db.conn, "agent", name).await?;
    Ok(MemoryView {
        scope: Scope::Space,
        agent: slug(name),
        layer: Some(DraftLayer {
            version,
            author: Some(author),
        }),
    })
}

/// The draft's layer holding one file.
async fn filled(h: &Harness, name: &str) -> Result<MemoryView> {
    let view = draft(h, &h.admin_cookie, h.admin_id, name).await?;
    put(
        &h.stores,
        &view,
        "notes",
        None,
        &md("N", "draft"),
        MemoryAuthor::Run(Uuid::new_v4()),
    )
    .await?;
    anyhow::ensure!(layer_rows(&h.db.conn, view.layer_id().unwrap_or_default()).await? == 2);
    Ok(view)
}

fn gone(h: &Harness, view: &MemoryView) -> impl std::future::Future<Output = Result<()>> {
    let (stores, view) = (h.stores.clone(), view.clone());
    async move {
        let out = put(
            &stores,
            &view,
            "x",
            None,
            &md("X", ""),
            MemoryAuthor::Run(Uuid::new_v4()),
        )
        .await?;
        anyhow::ensure!(
            out == MemoryWriteOutcome::Refused(MemoryRefusal::LayerGone),
            "{out:?}"
        );
        let read = stores.memory().snapshot(&view).await;
        anyhow::ensure!(matches!(read, Err(StoreError::DraftLayerGone)), "{read:?}");
        Ok(())
    }
}

#[tokio::test]
async fn a_layer_overlays_the_live_files_and_leaves_them_untouched() -> Result<()> {
    let h = api_support::setup().await?;
    crate::memory_support::space_agent(&h.stores, h.admin_id, "mem", "raw").await?;
    let v = live("mem");
    let run = MemoryAuthor::Run(Uuid::new_v4());
    put(&h.stores, &v, "a", None, &md("A", "live"), run).await?;
    put(&h.stores, &v, "b", None, &md("B", "live"), run).await?;
    // A draft of the agent: its runs' layer.
    let mut body = serde_json::to_value(spec("raw"))?;
    body["description"] = json!("changed");
    let (status, made) = admin(&h, Method::PUT, "/api/agents/mem", Some(body)).await;
    assert!(status.is_success(), "{made:?}");
    let layer = MemoryView {
        layer: Some(DraftLayer {
            version: pending_version(&h.db.conn, "agent", "mem").await?,
            author: Some(h.admin_id),
        }),
        ..v.clone()
    };
    let drafter = MemoryAuthor::Run(Uuid::new_v4());
    let a2 = put(&h.stores, &layer, "a", Some(1), &md("A", "draft"), drafter).await?;
    assert_eq!(version(&a2), 2, "the layer continues the live version");
    assert_eq!(
        delete(&h.stores, &layer, "b", Some(1), drafter).await?,
        MemoryWriteOutcome::Deleted { version: 2 }
    );
    put(
        &h.stores,
        &layer,
        "c",
        None,
        &md("C", "draft only"),
        drafter,
    )
    .await?;

    let store = h.stores.memory();
    let seen: Vec<(String, Option<String>)> = store
        .snapshot(&layer)
        .await?
        .into_iter()
        .map(|f| (f.file, f.content))
        .collect();
    assert_eq!(
        seen,
        [
            ("a".to_owned(), Some(md("A", "draft"))),
            ("c".to_owned(), Some(md("C", "draft only"))),
        ]
    );
    let live_files: Vec<(String, i64)> = store
        .snapshot(&v)
        .await?
        .into_iter()
        .map(|f| (f.file, f.version))
        .collect();
    assert_eq!(live_files, [("a".to_owned(), 1), ("b".to_owned(), 1)]);
    assert_eq!(
        crate::memory_support::changes(&h.stores, &layer)
            .await?
            .len(),
        3
    );
    assert_eq!(
        crate::memory_support::changes(&h.stores, &v).await?.len(),
        2,
        "the live log holds no layer change"
    );
    assert_eq!(
        store.unread_count(&layer).await?,
        0,
        "a layer's changes are never unread"
    );
    assert_eq!(store.unread_count(&v).await?, 2);
    h.db.teardown().await
}

async fn decided_layer_is_empty(decision: &str) -> Result<()> {
    let h = api_support::setup().await?;
    let view = filled(&h, &format!("decided-{decision}")).await?;
    let other = filled(&h, "bystander").await?;
    let layer = view.layer_id().unwrap_or_default();
    decide(&h, &layer.to_string(), decision).await?;
    assert_eq!(
        layer_rows(&h.db.conn, layer).await?,
        0,
        "{decision} left rows"
    );
    assert_eq!(
        layer_rows(&h.db.conn, other.layer_id().unwrap_or_default()).await?,
        2,
        "{decision} reached another layer"
    );
    gone(&h, &view).await?;
    h.db.teardown().await
}

#[tokio::test]
async fn approving_a_draft_deletes_its_memory_layer() -> Result<()> {
    decided_layer_is_empty("approve").await
}

#[tokio::test]
async fn rejecting_a_draft_deletes_its_memory_layer() -> Result<()> {
    decided_layer_is_empty("reject").await
}

#[tokio::test]
async fn discarding_a_draft_deletes_its_memory_layer() -> Result<()> {
    decided_layer_is_empty("discard").await
}

#[tokio::test]
async fn withdrawing_a_draft_deletes_its_memory_layer() -> Result<()> {
    let h = api_support::setup().await?;
    let view = filled(&h, "withdrawn").await?;
    let (status, body) = admin(&h, Method::DELETE, "/api/agents/withdrawn", None).await;
    assert!(status.is_success(), "{status} {body:?}");
    assert_eq!(
        layer_rows(&h.db.conn, view.layer_id().unwrap_or_default()).await?,
        0
    );
    gone(&h, &view).await?;
    h.db.teardown().await
}

#[tokio::test]
async fn a_takeover_and_the_authors_deletion_empty_the_layer() -> Result<()> {
    let h = api_support::setup().await?;
    let (author, author_cookie) = h.cookie_for(&["member", "editor"]).await?;
    let (_, other) = h.cookie_for(&["member", "editor"]).await?;
    let taken = draft(&h, &author_cookie, author, "taken").await?;
    put(
        &h.stores,
        &taken,
        "notes",
        None,
        &md("N", ""),
        MemoryAuthor::Run(Uuid::new_v4()),
    )
    .await?;
    let mut body = serde_json::to_value(spec("raw"))?;
    body["description"] = json!("mine now");
    let (status, made) =
        with_cookie(&h, &other, Method::PUT, "/api/agents/taken", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{made:?}");
    assert_eq!(
        layer_rows(&h.db.conn, taken.layer_id().unwrap_or_default()).await?,
        0
    );
    gone(&h, &taken).await?;

    let (leaver, leaver_cookie) = h.cookie_for(&["member", "editor"]).await?;
    let left = draft(&h, &leaver_cookie, leaver, "left").await?;
    put(
        &h.stores,
        &left,
        "notes",
        None,
        &md("N", ""),
        MemoryAuthor::Run(Uuid::new_v4()),
    )
    .await?;
    h.stores.user().delete(leaver).await?;
    assert_eq!(
        layer_rows(&h.db.conn, left.layer_id().unwrap_or_default()).await?,
        0
    );
    h.db.teardown().await
}

#[tokio::test]
async fn a_stale_layer_write_never_copies_live_text_into_the_layer() -> Result<()> {
    let h = api_support::setup().await?;
    crate::memory_support::space_agent(&h.stores, h.admin_id, "mem", "raw").await?;
    let v = live("mem");
    let other = MemoryAuthor::Run(Uuid::new_v4());
    for file in ["a", "b"] {
        put(&h.stores, &v, file, None, &md("Live", "v1"), other).await?;
        // Changed live after the draft run's start: its base 1 is stale.
        put(
            &h.stores,
            &v,
            file,
            Some(1),
            &md("Live", "newer secret"),
            other,
        )
        .await?;
    }
    let mut body = serde_json::to_value(spec("raw"))?;
    body["description"] = json!("changed");
    let (status, made) = admin(&h, Method::PUT, "/api/agents/mem", Some(body)).await;
    assert!(status.is_success(), "{made:?}");
    let layer = MemoryView {
        layer: Some(DraftLayer {
            version: pending_version(&h.db.conn, "agent", "mem").await?,
            author: Some(h.admin_id),
        }),
        ..v.clone()
    };
    let drafter = MemoryAuthor::Run(Uuid::new_v4());
    let out = put(
        &h.stores,
        &layer,
        "a",
        Some(1),
        &md("Draft", "mine"),
        drafter,
    )
    .await?;
    assert_eq!(
        out,
        MemoryWriteOutcome::Stored {
            version: 3,
            conflict: true,
            content: None
        },
        "the incoming side alone, nothing returned"
    );
    assert_eq!(
        delete(&h.stores, &layer, "b", Some(1), drafter).await?,
        MemoryWriteOutcome::Deleted { version: 3 }
    );
    let store = h.stores.memory();
    let seen: Vec<(String, Option<String>, bool)> = store
        .snapshot(&layer)
        .await?
        .into_iter()
        .map(|f| (f.file, f.content, f.conflict))
        .collect();
    assert_eq!(seen, [("a".to_owned(), Some(md("Draft", "mine")), true)]);
    for change in crate::memory_support::changes(&h.stores, &layer).await? {
        let full = store
            .change(&layer, change.id, false)
            .await?
            .expect("logged");
        assert!(
            !full.after.unwrap_or_default().contains("newer secret"),
            "no live text after a layer change"
        );
        // The live text stays a `before` a layer-only reader never sees.
        let hidden = store
            .change(&layer, change.id, true)
            .await?
            .expect("logged");
        assert_eq!(hidden.before, None);
    }
    // The live files are untouched.
    let live_files: Vec<(String, i64)> = store
        .snapshot(&v)
        .await?
        .into_iter()
        .map(|f| (f.file, f.version))
        .collect();
    assert_eq!(live_files, [("a".to_owned(), 2), ("b".to_owned(), 2)]);
    h.db.teardown().await
}
