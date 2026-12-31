//! The memory store's limits (issue #65): a write that grows past `max_files` / `max_bytes` is
//! refused, a merge is exempt up to twice `max_bytes` (the run's write is never lost on a stale
//! version) and keeps only the incoming side past it, and an off, badly named or briefless memory
//! is refused.

use crate::api_support;
use crate::memory_support::{live, md, space_agent, version};

use anyhow::Result;
use uuid::Uuid;

use switchyard::agent::memory::{MemoryLimits, MemoryRefusal};
use switchyard::model::{
    MemoryAuthor, MemoryChangeKind, MemoryEdit, MemoryWrite, MemoryWriteOutcome,
};

fn run() -> MemoryAuthor {
    MemoryAuthor::Run(Uuid::new_v4())
}

#[tokio::test]
async fn limits_refuse_what_grows_past_them() -> Result<()> {
    let h = api_support::setup().await?;
    space_agent(&h.stores, h.admin_id, "mem", "raw").await?;
    let v = live("mem");
    let store = h.stores.memory();
    let tight = MemoryLimits {
        max_files: 2,
        max_bytes: 80,
    };
    let write = |file: &str, base: Option<i64>, content: String, by: MemoryAuthor| MemoryWrite {
        file: file.to_owned(),
        base,
        edit: MemoryEdit::Put(content),
        by,
    };
    let a = run();
    for f in ["a", "b"] {
        store
            .apply(&v, &write(f, None, md(f, ""), a), tight, &[])
            .await?;
    }
    let refused = |r| MemoryWriteOutcome::Refused(r);
    assert_eq!(
        store
            .apply(&v, &write("c", None, md("c", ""), a), tight, &[])
            .await?,
        refused(MemoryRefusal::TooManyFiles)
    );
    assert_eq!(
        store
            .apply(
                &v,
                &write("a", Some(1), md("a", &"x".repeat(80)), a),
                tight,
                &[]
            )
            .await?,
        refused(MemoryRefusal::TooLarge)
    );
    // Two runs' bodies each fit; merged they do not — the merge is stored anyway within twice
    // the limit (the run's write is never lost on a stale version), and the next write must
    // shrink it.
    let other = run();
    store
        .apply(
            &v,
            &write("a", Some(1), md("a", &"y".repeat(14)), other),
            tight,
            &[],
        )
        .await?;
    let late = run();
    let merged = store
        .apply(
            &v,
            &write("a", Some(1), md("a", &"z".repeat(14)), late),
            tight,
            &[],
        )
        .await?;
    assert!(
        matches!(
            merged,
            MemoryWriteOutcome::Stored {
                version: 3,
                conflict: true,
                ..
            }
        ),
        "{merged:?}"
    );
    let file = store.get(&v, "a").await?.expect("the merged file");
    assert!(file.bytes > tight.max_bytes, "over the limit");
    assert_eq!(
        store
            .apply(
                &v,
                &write("a", Some(3), md("a", &"w".repeat(200)), late),
                tight,
                &[]
            )
            .await?,
        refused(MemoryRefusal::TooLarge),
        "a clean write over the limit that grows is still refused"
    );
    assert_eq!(
        version(
            &store
                .apply(&v, &write("a", Some(3), md("a", "ok"), late), tight, &[])
                .await?
        ),
        4
    );
    let off = MemoryLimits {
        max_files: 0,
        max_bytes: 0,
    };
    assert_eq!(
        store
            .apply(&v, &write("d", None, md("d", ""), a), off, &[])
            .await?,
        refused(MemoryRefusal::Disabled)
    );
    assert_eq!(
        store
            .apply(&v, &write("Bad.md", None, md("d", ""), a), tight, &[])
            .await?,
        refused(MemoryRefusal::BadSlug)
    );
    assert_eq!(
        store
            .apply(&v, &write("d", None, "no brief".into(), a), tight, &[])
            .await?,
        refused(MemoryRefusal::BadH1)
    );
    h.db.teardown().await
}

#[tokio::test]
async fn a_merge_past_twice_the_limit_keeps_the_incoming_side() -> Result<()> {
    let h = api_support::setup().await?;
    space_agent(&h.stores, h.admin_id, "mem", "raw").await?;
    let v = live("mem");
    let store = h.stores.memory();
    let tight = MemoryLimits {
        max_files: 2,
        max_bytes: 40,
    };
    let write = |base: Option<i64>, content: String, by: MemoryAuthor| MemoryWrite {
        file: "a".to_owned(),
        base,
        edit: MemoryEdit::Put(content),
        by,
    };
    store
        .apply(&v, &write(None, md("a", ""), run()), tight, &[])
        .await?;
    let stored = md("a", &"y".repeat(14));
    store
        .apply(&v, &write(Some(1), stored.clone(), run()), tight, &[])
        .await?;
    // Merged, both bodies come to over 80 bytes: only the incoming one is kept, flagged.
    let incoming = md("a", &"z".repeat(14));
    let out = store
        .apply(&v, &write(Some(1), incoming.clone(), run()), tight, &[])
        .await?;
    assert_eq!(
        out,
        MemoryWriteOutcome::Stored {
            version: 3,
            conflict: true,
            content: None,
        }
    );
    let file = store.get(&v, "a").await?.expect("the file");
    assert_eq!(file.content.as_deref(), Some(incoming.as_str()));
    let logged = &crate::memory_support::changes(&h.stores, &v).await?[0];
    assert_eq!(logged.kind, MemoryChangeKind::Conflict);
    let detail = store
        .change(&v, logged.id, false)
        .await?
        .expect("the change");
    assert_eq!(
        detail.before.as_deref(),
        Some(stored.as_str()),
        "the replaced side"
    );
    h.db.teardown().await
}
