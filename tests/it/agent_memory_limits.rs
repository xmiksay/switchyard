//! The memory store's limits (issue #65): a write that grows past `max_files` / `max_bytes` is
//! refused, a merge is exempt (the run's write is never lost on a stale version), and an off,
//! badly named or briefless memory is refused.

use crate::api_support;
use crate::memory_support::{live, md, space_agent, version};

use anyhow::Result;
use uuid::Uuid;

use switchyard::agent::memory::{MemoryLimits, MemoryRefusal};
use switchyard::model::{MemoryAuthor, MemoryEdit, MemoryWrite, MemoryWriteOutcome};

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
        max_bytes: 40,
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
                &write("a", Some(1), md("a", &"x".repeat(40)), a),
                tight,
                &[]
            )
            .await?,
        refused(MemoryRefusal::TooLarge)
    );
    // Two runs' bodies each fit; merged they do not — the merge is stored anyway (the run's
    // write is never lost on a stale version), and the next write must shrink it.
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
