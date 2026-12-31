//! The memory store's edges (issue #65): the retention sweep waits for a write's lock, a write
//! whose row vanished fails instead of acking, a base of version 0 is no file, and a run's
//! rewrites of one file fold into one unread change under a fresh id.

use crate::api_support;
use crate::memory_support::{changes, delete, live, md, put, space_agent};

use anyhow::Result;
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};
use uuid::Uuid;

use switchyard::model::{
    MemoryAckScope, MemoryAuthor, MemoryChangeKind, MemoryWriteOutcome, Scope,
};

/// `store::memory_sql::LOCK_CLASS`.
const LOCK_CLASS: i32 = 0x5359_4D4D;

fn sql(text: &str) -> Statement {
    Statement::from_string(DatabaseBackend::Postgres, text)
}

#[tokio::test]
async fn the_tombstone_sweep_waits_for_the_agents_write_lock() -> Result<()> {
    let h = api_support::setup().await?;
    space_agent(&h.stores, h.admin_id, "mem", "raw").await?;
    let v = live("mem");
    let r = MemoryAuthor::Run(Uuid::new_v4());
    put(&h.stores, &v, "gone", None, &md("G", ""), r).await?;
    delete(&h.stores, &v, "gone", Some(1), r).await?;
    let store = h.stores.memory();
    store
        .ack(
            Scope::Space,
            &v.agent,
            &MemoryAckScope::Through(i64::MAX),
            h.admin_id,
        )
        .await?;
    // A write holding the agent's lock (as `apply` does between reading the tombstone and
    // updating it in place).
    let held = h.db.conn.begin().await?;
    held.execute(sql(&format!(
        "SELECT pg_advisory_xact_lock({LOCK_CLASS}, hashtext('mem'))"
    )))
    .await?;
    let later = chrono::Utc::now() + chrono::Duration::days(1);
    let sweep = tokio::spawn({
        let store = store.clone();
        async move { store.purge_tombstones(later).await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!sweep.is_finished(), "the sweep waits for the lock");
    held.commit().await?;
    assert_eq!(sweep.await??, 1);
    assert!(store.get(&v, "gone").await?.is_none());
    h.db.teardown().await
}

#[tokio::test]
async fn a_write_whose_row_vanished_fails_and_logs_nothing() -> Result<()> {
    let h = api_support::setup().await?;
    space_agent(&h.stores, h.admin_id, "mem", "raw").await?;
    let v = live("mem");
    put(
        &h.stores,
        &v,
        "notes",
        None,
        &md("N", "one"),
        MemoryAuthor::Run(Uuid::new_v4()),
    )
    .await?;
    // Every update of the row now matches nothing, as if the row went under the write.
    for s in [
        "CREATE FUNCTION skip_update() RETURNS trigger LANGUAGE plpgsql AS $$ \
         BEGIN RETURN NULL; END $$",
        "CREATE TRIGGER skip BEFORE UPDATE ON agent_memory_files \
         FOR EACH ROW EXECUTE FUNCTION skip_update()",
    ] {
        h.db.conn.execute(sql(s)).await?;
    }
    let out = put(
        &h.stores,
        &v,
        "notes",
        Some(1),
        &md("N", "two"),
        MemoryAuthor::Run(Uuid::new_v4()),
    )
    .await;
    assert!(out.is_err(), "{out:?}");
    assert_eq!(changes(&h.stores, &v).await?.len(), 1, "nothing logged");
    h.db.teardown().await
}

#[tokio::test]
async fn a_base_of_version_zero_is_no_file() -> Result<()> {
    let h = api_support::setup().await?;
    space_agent(&h.stores, h.admin_id, "mem", "raw").await?;
    let v = live("mem");
    let r = MemoryAuthor::Run(Uuid::new_v4());
    // A delete of a file the server never had answers version 0 ...
    assert_eq!(
        delete(&h.stores, &v, "notes", None, r).await?,
        MemoryWriteOutcome::Deleted { version: 0 }
    );
    // ... which a runner's next put may carry as its base: a create, no conflict.
    put(&h.stores, &v, "notes", Some(0), &md("N", ""), r).await?;
    let logged = changes(&h.stores, &v).await?;
    assert_eq!(logged.len(), 1);
    assert_eq!(logged[0].kind, MemoryChangeKind::Create);
    h.db.teardown().await
}

#[tokio::test]
async fn a_runs_rewrites_of_one_file_fold_into_one_unread_change() -> Result<()> {
    let h = api_support::setup().await?;
    space_agent(&h.stores, h.admin_id, "mem", "raw").await?;
    let v = live("mem");
    let r = MemoryAuthor::Run(Uuid::new_v4());
    for (base, body) in [(None, "one"), (Some(1), "two"), (Some(2), "three")] {
        put(&h.stores, &v, "notes", base, &md("N", body), r).await?;
    }
    let logged = changes(&h.stores, &v).await?;
    assert_eq!(logged.len(), 1, "{logged:?}");
    let store = h.stores.memory();
    let one = store
        .change(&v, logged[0].id, false)
        .await?
        .expect("the change");
    assert_eq!(
        (one.kind, one.version, one.before, one.after.as_deref()),
        (
            MemoryChangeKind::Create,
            3,
            None,
            Some(md("N", "three").as_str())
        )
    );
    // Another run's change between them, or an acknowledgement, starts a new row.
    let other = MemoryAuthor::Run(Uuid::new_v4());
    put(&h.stores, &v, "notes", Some(3), &md("N", "other"), other).await?;
    put(&h.stores, &v, "notes", Some(4), &md("N", "mine"), r).await?;
    assert_eq!(changes(&h.stores, &v).await?.len(), 3);
    store
        .ack(
            Scope::Space,
            &v.agent,
            &MemoryAckScope::Through(i64::MAX),
            h.admin_id,
        )
        .await?;
    put(&h.stores, &v, "notes", Some(5), &md("N", "again"), r).await?;
    assert_eq!(changes(&h.stores, &v).await?.len(), 4);
    h.db.teardown().await
}

#[tokio::test]
async fn an_ack_of_a_folded_changes_old_id_leaves_the_newer_text_unread() -> Result<()> {
    let h = api_support::setup().await?;
    space_agent(&h.stores, h.admin_id, "mem", "raw").await?;
    let v = live("mem");
    let r = MemoryAuthor::Run(Uuid::new_v4());
    put(&h.stores, &v, "notes", None, &md("N", "seen"), r).await?;
    let seen = changes(&h.stores, &v).await?[0].id;
    // The reader saw "seen"; the run rewrites it before their acknowledgement lands.
    put(&h.stores, &v, "notes", Some(1), &md("N", "unseen"), r).await?;
    let store = h.stores.memory();
    for scope in [
        MemoryAckScope::Ids(vec![seen]),
        MemoryAckScope::Through(seen),
    ] {
        store
            .ack(Scope::Space, &v.agent, &scope, h.admin_id)
            .await?;
    }
    let logged = changes(&h.stores, &v).await?;
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert!(logged[0].id > seen, "the fold moved to a fresh id");
    assert!(
        logged[0].acknowledged_at.is_none(),
        "the newer text stays unread"
    );
    assert_eq!(logged[0].before, None, "the first before is kept");
    assert_eq!(logged[0].kind, MemoryChangeKind::Create);
    h.db.teardown().await
}
