//! The memory store (issue #65): versions that continue past a tombstone, a stale run's write
//! merged (the brief the last write's, both bodies between markers, flagged), a run never
//! conflicting with itself, a stale delete keeping the file, the limits, masking, a person's
//! write never merging and clearing the flag. The change log: `agent_memory_log`.

use crate::api_support;
use crate::memory_support::{delete, live, md, put, space_agent, version};

use anyhow::Result;
use uuid::Uuid;

use switchyard::agent::memory::{MemoryLimits, MemoryRefusal};
use switchyard::model::{
    MemoryAuthor, MemoryChangeKind, MemoryEdit, MemoryWrite, MemoryWriteOutcome, Scope,
};

fn run() -> MemoryAuthor {
    MemoryAuthor::Run(Uuid::new_v4())
}

#[tokio::test]
async fn versions_continue_past_a_tombstone_and_every_change_is_logged() -> Result<()> {
    let h = api_support::setup().await?;
    space_agent(&h.stores, h.admin_id, "mem", "raw").await?;
    let v = live("mem");
    let a = run();
    let first = put(&h.stores, &v, "notes", None, &md("Notes", "one"), a).await?;
    assert_eq!(
        first,
        MemoryWriteOutcome::Stored {
            version: 1,
            conflict: false,
            content: None
        }
    );
    let b = run();
    assert_eq!(
        version(&put(&h.stores, &v, "notes", Some(1), &md("Notes", "two"), b).await?),
        2
    );
    // The same content again changes nothing.
    let same = put(&h.stores, &v, "notes", Some(2), &md("Notes", "two"), b).await?;
    assert_eq!(version(&same), 2);
    assert_eq!(
        delete(&h.stores, &v, "notes", Some(2), b).await?,
        MemoryWriteOutcome::Deleted { version: 3 }
    );
    let store = h.stores.memory();
    assert!(store.list(&v, false).await?.is_empty());
    let tomb = store.get(&v, "notes").await?.expect("a tombstone");
    assert!(tomb.deleted() && tomb.version == 3);
    let again = put(&h.stores, &v, "notes", None, &md("Back", "three"), run()).await?;
    assert_eq!(version(&again), 4, "a recreation continues the version");
    let kinds: Vec<MemoryChangeKind> = store.changes(&v).await?.iter().map(|c| c.kind).collect();
    use MemoryChangeKind::{Create, Delete, Update};
    assert_eq!(kinds, [Create, Delete, Update, Create], "newest first");
    let changes = store.changes(&v).await?;
    let detail = store.change(&v, changes[2].id).await?.expect("the update");
    assert_eq!(
        (detail.before.as_deref(), detail.after.as_deref()),
        (Some("# Notes\none"), Some("# Notes\ntwo"))
    );
    assert_eq!(store.unread_count(&v).await?, 4);
    h.db.teardown().await
}

#[tokio::test]
async fn a_stale_run_merges_and_a_run_never_conflicts_with_itself() -> Result<()> {
    let h = api_support::setup().await?;
    space_agent(&h.stores, h.admin_id, "mem", "raw").await?;
    let v = live("mem");
    let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
    put(
        &h.stores,
        &v,
        "notes",
        None,
        &md("Old", "base"),
        MemoryAuthor::Run(a),
    )
    .await?;
    put(
        &h.stores,
        &v,
        "notes",
        Some(1),
        &md("By B", "from B"),
        MemoryAuthor::Run(b),
    )
    .await?;
    let merged = put(
        &h.stores,
        &v,
        "notes",
        Some(1),
        &md("By A", "from A"),
        MemoryAuthor::Run(a),
    )
    .await?;
    let expected = format!("# By A\n<<<<<<< stored\nfrom B\n=======\nfrom A\n>>>>>>> run {a}\n");
    assert_eq!(
        merged,
        MemoryWriteOutcome::Stored {
            version: 3,
            conflict: true,
            content: Some(expected.clone()),
        },
        "the brief is the last write's, the body keeps both"
    );
    let store = h.stores.memory();
    let file = store.get(&v, "notes").await?.expect("the file");
    assert_eq!((file.h1.as_deref(), file.conflict), (Some("By A"), true));
    assert_eq!(store.changes(&v).await?[0].kind, MemoryChangeKind::Conflict);
    assert_eq!(store.conflicts(Scope::Space).await?.len(), 1);
    // A wrote last: its stale base is a fast-forward, and a body without markers clears the flag.
    let ff = put(
        &h.stores,
        &v,
        "notes",
        Some(1),
        &md("Resolved", "both"),
        MemoryAuthor::Run(a),
    )
    .await?;
    assert_eq!(
        ff,
        MemoryWriteOutcome::Stored {
            version: 4,
            conflict: false,
            content: None
        }
    );
    assert!(store.conflicts(Scope::Space).await?.is_empty());
    h.db.teardown().await
}

#[tokio::test]
async fn a_stale_delete_keeps_the_newer_file_and_a_stale_put_recreates_a_deleted_one() -> Result<()>
{
    let h = api_support::setup().await?;
    space_agent(&h.stores, h.admin_id, "mem", "raw").await?;
    let v = live("mem");
    put(&h.stores, &v, "notes", None, &md("N", "one"), run()).await?;
    put(&h.stores, &v, "notes", Some(1), &md("N", "newer"), run()).await?;
    let kept = delete(&h.stores, &v, "notes", Some(1), run()).await?;
    assert_eq!(
        kept,
        MemoryWriteOutcome::Stored {
            version: 3,
            conflict: true,
            content: Some(md("N", "newer")),
        }
    );
    let store = h.stores.memory();
    assert_eq!(store.changes(&v).await?[0].kind, MemoryChangeKind::Conflict);

    put(&h.stores, &v, "gone", None, &md("G", "x"), run()).await?;
    delete(&h.stores, &v, "gone", Some(1), run()).await?;
    let back = put(&h.stores, &v, "gone", Some(1), &md("G", "edited"), run()).await?;
    assert_eq!(version(&back), 3, "newer content beats the delete");
    assert_eq!(store.changes(&v).await?[0].kind, MemoryChangeKind::Conflict);
    h.db.teardown().await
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
    // Two runs' bodies each fit; merged they do not.
    let other = run();
    store
        .apply(
            &v,
            &write("a", Some(1), md("a", &"y".repeat(14)), other),
            tight,
            &[],
        )
        .await?;
    assert_eq!(
        store
            .apply(
                &v,
                &write("a", Some(1), md("a", &"z".repeat(14)), run()),
                tight,
                &[]
            )
            .await?,
        refused(MemoryRefusal::TooLarge)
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
async fn secrets_are_masked_unless_short_or_numeric() -> Result<()> {
    let h = api_support::setup().await?;
    space_agent(&h.stores, h.admin_id, "mem", "raw").await?;
    let v = live("mem");
    let secrets = [
        b"hunter2-secret-long".to_vec(),
        b"abc".to_vec(),
        b"12345678".to_vec(),
    ];
    let w = MemoryWrite {
        file: "creds".into(),
        base: None,
        edit: MemoryEdit::Put(md("Creds", "pw hunter2-secret-long, abc, 12345678")),
        by: run(),
    };
    let out = h
        .stores
        .memory()
        .apply(&v, &w, MemoryLimits::default(), &secrets)
        .await?;
    let masked = md("Creds", "pw ***, abc, 12345678");
    assert_eq!(
        out,
        MemoryWriteOutcome::Stored {
            version: 1,
            conflict: false,
            content: Some(masked.clone()),
        },
        "what was stored differs from what was sent: it comes back"
    );
    let file = h.stores.memory().get(&v, "creds").await?.expect("stored");
    assert_eq!(file.content.as_deref(), Some(masked.as_str()));
    h.db.teardown().await
}

#[tokio::test]
async fn a_person_never_merges_and_their_save_resolves_a_conflict() -> Result<()> {
    let h = api_support::setup().await?;
    space_agent(&h.stores, h.admin_id, "mem", "raw").await?;
    let v = live("mem");
    let person = MemoryAuthor::User(h.admin_id);
    put(&h.stores, &v, "notes", None, &md("N", "one"), run()).await?;
    put(&h.stores, &v, "notes", Some(1), &md("N", "two"), run()).await?;
    put(&h.stores, &v, "notes", Some(1), &md("N", "three"), run()).await?;
    let store = h.stores.memory();
    assert!(store.get(&v, "notes").await?.expect("file").conflict);
    assert_eq!(
        put(&h.stores, &v, "notes", Some(1), &md("N", "mine"), person).await?,
        MemoryWriteOutcome::Stale { current: Some(3) }
    );
    assert_eq!(
        put(&h.stores, &v, "notes", None, &md("N", "mine"), person).await?,
        MemoryWriteOutcome::Stale { current: Some(3) },
        "creating over an existing file is stale too"
    );
    assert_eq!(
        version(
            &put(
                &h.stores,
                &v,
                "notes",
                Some(3),
                &md("N", "<<<<<<< stored\nkept"),
                person
            )
            .await?
        ),
        4
    );
    let file = store.get(&v, "notes").await?.expect("file");
    assert!(!file.conflict, "a person's save resolves, markers or not");
    assert_eq!(file.updated_by_user, Some(h.admin_id));
    let mine = &store.changes(&v).await?[0];
    assert_eq!(
        mine.acknowledged_by,
        Some(h.admin_id),
        "their own change is read"
    );
    assert_eq!(
        delete(&h.stores, &v, "missing", Some(1), person).await?,
        MemoryWriteOutcome::Missing
    );
    assert_eq!(
        delete(&h.stores, &v, "notes", Some(3), person).await?,
        MemoryWriteOutcome::Stale { current: Some(4) }
    );
    h.db.teardown().await
}
