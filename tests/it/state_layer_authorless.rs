//! Draft layers without a person behind them, and the layer checks around them (issue #85): a
//! hard-deleted author takes their drafts' layers along (the drafts stay, authorless), an author
//! change to or from none (a CLI proposal) empties the layer, a `hash` write to a dead layer is
//! refused, and a command's `state.read` (`StateStore::get_many`) is one snapshot of its keys.

use crate::common;
use crate::common::db_probe::{layer_rows, until_blocked};
use crate::state_layer::{pending_layer, space_script};

use anyhow::{Context, Result, anyhow};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};
use sea_orm_migration::{MigratorTrait, SchemaManager};
use serde_json::json;
use uuid::Uuid;

use common::ScratchDb;
use common::versions as v;
use switchyard::authz::Approver;
use switchyard::migration::Migrator;
use switchyard::model::{
    DraftLayer, Scope, StatePartition, StateWrite, StateWriteOutcome, VersionStatus,
};
use switchyard::store::{StateStore, StoreError, Stores};
use switchyard::versioning;

const KEYS: u64 = 10;

fn draft(version: Uuid, author: Option<Uuid>) -> StatePartition {
    StatePartition {
        scope: Scope::Space,
        layer: Some(DraftLayer { version, author }),
    }
}

/// Inserts one entry into draft layer `layer` over `conn` (a transaction holding the version
/// row, or the bare connection), as a draft run's write or a pre-#85 leftover would.
async fn insert_entry(conn: &impl ConnectionTrait, layer: Uuid, key: &str) -> Result<()> {
    conn.execute(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO state_entries (scope_kind, namespace, key, mode, value, version, layer) \
         VALUES ('space', 'ns', $1, 'value', '1', nextval('state_entry_version'), $2)",
        [key.into(), layer.into()],
    ))
    .await?;
    Ok(())
}

/// Re-proposes the script `slug` with `source` as `author` (`None`: the CLI).
async fn repropose(stores: &Stores, author: Option<Uuid>, slug: &str, source: &str) -> Result<()> {
    versioning::propose(
        stores,
        author,
        vec![v::script(&space_script(slug, source)?)],
    )
    .await
    .map_err(|e| anyhow!("proposing: {e}"))?;
    Ok(())
}

fn written(out: StateWriteOutcome) -> bool {
    matches!(out, StateWriteOutcome::Written(_))
}

#[tokio::test]
async fn deleting_the_author_drops_their_layers_and_keeps_the_drafts() -> Result<()> {
    let db = ScratchDb::create().await?;
    db.migrate_up().await?;
    let a = db.create_user().await?;
    let b = db.create_user_with(&["member", "editor"]).await?;
    let stores = Stores::for_tests(db.conn.clone());
    let state = StateStore::new(db.conn.clone());
    let layer = pending_layer(&stores, a, "orphan").await?;
    let kept = pending_layer(&stores, b, "kept").await?;
    for (version, author) in [(layer, a), (kept, b)] {
        let out = state
            .set(
                draft(version, Some(author)),
                "ns",
                "k",
                StateWrite::Value(json!(1)),
                None,
                KEYS,
            )
            .await?;
        assert!(written(out));
    }

    stores.user().delete(a).await?;
    assert_eq!(
        layer_rows(&db.conn, layer).await?,
        0,
        "the deleted author's layer is gone"
    );
    assert_eq!(
        layer_rows(&db.conn, kept).await?,
        1,
        "another author's layer stays"
    );
    let version = stores
        .version()
        .get(layer)
        .await?
        .context("the draft stays")?;
    assert_eq!(version.status, VersionStatus::Pending);
    assert_eq!(version.author, None);

    // An authorless layer (written by an admin) survives another authorless (CLI) proposal —
    // nobody new took it over — and is emptied once a person does.
    let out = state
        .set(
            draft(layer, None),
            "ns",
            "admin",
            StateWrite::Value(json!(2)),
            None,
            KEYS,
        )
        .await?;
    assert!(written(out));
    repropose(&stores, None, "orphan", "2").await?;
    assert_eq!(layer_rows(&db.conn, layer).await?, 1);
    repropose(&stores, Some(b), "orphan", "3").await?;
    assert_eq!(
        layer_rows(&db.conn, layer).await?,
        0,
        "none → a person empties the layer"
    );
    db.teardown().await
}

#[tokio::test]
async fn a_cli_proposal_over_an_authors_draft_empties_its_layer() -> Result<()> {
    let db = ScratchDb::create().await?;
    db.migrate_up().await?;
    let a = db.create_user().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let state = StateStore::new(db.conn.clone());
    let layer = pending_layer(&stores, a, "handed").await?;
    let mine = draft(layer, Some(a));
    let out = state
        .set(mine, "ns", "k", StateWrite::Value(json!(1)), None, KEYS)
        .await?;
    assert!(written(out));

    repropose(&stores, None, "handed", "2").await?;
    assert_eq!(
        layer_rows(&db.conn, layer).await?,
        0,
        "a person → none empties the layer"
    );
    let read = state.get(mine, "ns", "k").await;
    assert!(matches!(read, Err(StoreError::DraftLayerGone)), "{read:?}");
    db.teardown().await
}

/// A `hash` `set` and `cas` into a rejected draft's layer are refused `DraftLayerGone` and leave
/// nothing behind. It shows the refusal, not where it happens: whether the pre-check before the
/// KDF (`before_hashing`) or the write's locked re-check caught it looks the same from here.
#[tokio::test]
async fn a_hash_write_to_a_dead_layer_is_refused() -> Result<()> {
    let db = ScratchDb::create().await?;
    db.migrate_up().await?;
    let a = db.create_user().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let state = StateStore::new(db.conn.clone());
    let layer = pending_layer(&stores, a, "hashed").await?;
    let mine = draft(layer, Some(a));
    let hash = || StateWrite::Hash("secret".into());
    assert!(written(
        state.set(mine, "ns", "h", hash(), None, KEYS).await?
    ));

    let set = versioning::load_set(&stores, layer)
        .await?
        .context("open set")?;
    versioning::reject(&stores, &Approver::for_tests(a), layer, &set.hash)
        .await
        .map_err(|e| anyhow!("{e}"))?;
    let set = state.set(mine, "ns", "h", hash(), None, KEYS).await;
    assert!(matches!(set, Err(StoreError::DraftLayerGone)), "{set:?}");
    let cas = state.cas(mine, "ns", "h", 0, hash(), None, KEYS).await;
    assert!(matches!(cas, Err(StoreError::DraftLayerGone)), "{cas:?}");
    assert_eq!(layer_rows(&db.conn, layer).await?, 0);
    db.teardown().await
}

#[tokio::test]
async fn get_many_reads_a_layer_over_the_space_in_one_go() -> Result<()> {
    let db = ScratchDb::create().await?;
    db.migrate_up().await?;
    let a = db.create_user().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let state = StateStore::new(db.conn.clone());
    let layer = pending_layer(&stores, a, "many").await?;
    let mine = draft(layer, Some(a));
    let value = |n: i64| StateWrite::Value(json!(n));
    for key in ["through", "over", "hidden"] {
        state
            .set(Scope::Space, "ns", key, value(1), None, KEYS)
            .await?;
    }
    state.set(mine, "ns", "over", value(2), None, KEYS).await?;
    state.set(mine, "ns", "own", value(3), None, KEYS).await?;
    assert!(state.delete(mine, "ns", "hidden").await?);

    let keys = [
        ("ns", "through"),
        ("ns", "over"),
        ("ns", "hidden"),
        ("ns", "own"),
        ("ns", "missing"),
    ];
    let got = state.get_many(mine, &keys).await?;
    let value_of = |key: &str| {
        got.get(&("ns".to_owned(), key.to_owned()))
            .and_then(|e| e.value.clone())
    };
    assert_eq!(value_of("through"), Some(json!(1)));
    assert_eq!(value_of("over"), Some(json!(2)));
    assert_eq!(value_of("own"), Some(json!(3)));
    assert_eq!(
        got.len(),
        3,
        "a tombstone and a missing key are absent: {got:?}"
    );
    // The space itself never sees the layer.
    let space = state.get_many(Scope::Space, &keys).await?;
    assert_eq!(space.len(), 3);
    assert!(state.get_many(mine, &[]).await?.is_empty());

    // Taken over: the whole read is refused, not a part of it.
    let b = db.create_user_with(&["member", "editor"]).await?;
    repropose(&stores, Some(b), "many", "2").await?;
    let gone = state.get_many(mine, &keys).await;
    assert!(matches!(gone, Err(StoreError::DraftLayerGone)), "{gone:?}");
    db.teardown().await
}

/// A draft run holding its version row (`FOR SHARE`) writes into the layer and commits while the
/// author's deletion waits for that row: the deletion must still find the entry. It reads the
/// layer's rows only after its version lock is granted — one locking statement would delete
/// from its start snapshot and leave the entry behind, authorless.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_the_author_drops_an_entry_committed_while_it_waited() -> Result<()> {
    let db = ScratchDb::create().await?;
    db.migrate_up().await?;
    let a = db.create_user().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let layer = pending_layer(&stores, a, "raced").await?;

    let run = db.conn.begin().await?;
    run.execute(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT 1 FROM versions WHERE id = $1 FOR SHARE",
        [layer.into()],
    ))
    .await?;
    insert_entry(&run, layer, "late").await?;

    let deletion = tokio::spawn(async move { stores.user().delete(a).await });
    until_blocked(&db.conn, 1).await?;
    assert!(!deletion.is_finished(), "the deletion did not wait");
    run.commit().await?;

    deletion.await??;
    assert_eq!(
        layer_rows(&db.conn, layer).await?,
        0,
        "the entry committed while the deletion waited stayed"
    );
    db.teardown().await
}

/// m0026 deletes what decided drafts and deleted authors left before #85 — the layers of
/// versions no longer pending, and of authorless ones a draft run wrote to, unless an existing
/// person edited them after the last run — and keeps a live draft's layer, a CLI proposal's
/// (authorless, never run as a draft), which an admin edits, and one an admin edited after a CLI
/// proposal took an author's run draft over.
#[tokio::test]
async fn m0026_deletes_orphaned_layers_and_keeps_live_ones() -> Result<()> {
    let db = ScratchDb::create().await?;
    let a = db.create_user().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let decided = pending_layer(&stores, a, "decided").await?;
    let live = pending_layer(&stores, a, "live").await?;
    repropose(&stores, None, "seeded", "1").await?;
    let seeded = version_of(&stores, "seeded").await?;
    let set = versioning::load_set(&stores, decided)
        .await?
        .context("open set")?;
    versioning::reject(&stores, &Approver::for_tests(a), decided, &set.hash)
        .await
        .map_err(|e| anyhow!("{e}"))?;
    let orphan = orphaned(&stores, &db.conn, a, "orphaned").await?;
    // The deleted author's own `/api/state` edit after the run keeps nothing: its `actor_id`
    // names nobody any more.
    let self_edited = orphaned(&stores, &db.conn, a, "self-edited").await?;
    edited(&db.conn, Uuid::new_v4(), self_edited, "0").await?;
    // An existing admin's edit before the last run started keeps nothing either.
    let early = orphaned(&stores, &db.conn, a, "early").await?;
    edited(&db.conn, a, early, "2 minutes").await?;
    // An author's draft run, then a CLI takeover (which empties the layer), then an admin's
    // edit over `/api/state` — audited after the run started: the admin's layer, kept.
    let taken = pending_layer(&stores, a, "taken").await?;
    draft_run(&db.conn, taken).await?;
    repropose(&stores, None, "taken", "2").await?;
    edited(&db.conn, a, taken, "0").await?;
    let layers = [decided, orphan, self_edited, early, live, seeded, taken];
    for layer in layers {
        insert_entry(&db.conn, layer, "left").await?;
    }

    // A scratch database is a copy of the migrated template, so m0026 already ran on it (over
    // nothing); run it once more over this world, whatever migrations follow it.
    let m0026 = Migrator::migrations()
        .into_iter()
        .find(|m| m.name() == "m0026_orphan_state_layers")
        .context("m0026 is registered")?;
    m0026
        .up(&SchemaManager::new(&db.conn))
        .await
        .context("m0026")?;
    let mut left = Vec::new();
    for layer in layers {
        left.push(layer_rows(&db.conn, layer).await?);
    }
    // decided, orphaned, self-edited, early edit: gone; live, CLI proposal, admin's after a
    // CLI takeover: kept.
    assert_eq!(left, [0, 0, 0, 0, 1, 1, 1]);
    db.teardown().await
}

/// A pending draft of `slug` by `author` as a user's deletion left it before #85: authorless,
/// with a draft run that wrote to its layer — only an author's draft can have had one.
async fn orphaned(
    stores: &Stores,
    conn: &impl ConnectionTrait,
    author: Uuid,
    slug: &str,
) -> Result<Uuid> {
    let layer = pending_layer(stores, author, slug).await?;
    conn.execute(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "UPDATE versions SET author_id = NULL WHERE id = $1",
        [layer.into()],
    ))
    .await?;
    draft_run(conn, layer).await?;
    Ok(layer)
}

/// The audit row of `actor`'s `/api/state` edit of `layer`, made `ago` (an interval) before now.
async fn edited(conn: &impl ConnectionTrait, actor: Uuid, layer: Uuid, ago: &str) -> Result<()> {
    conn.execute(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO state_changes (at, actor_id, scope_kind, layer, namespace, key, op, mode) \
         VALUES (now() - $3::interval, $1, 'space', $2, 'ns', 'left', 'set', 'value')",
        [actor.into(), layer.into(), ago.into()],
    ))
    .await?;
    Ok(())
}

/// A finished draft run of `layer`, started a minute ago — before anything the test does next.
async fn draft_run(conn: &impl ConnectionTrait, layer: Uuid) -> Result<()> {
    conn.execute(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO runs (scope_kind, tool_name, target_kind, target_slug, caller_kind, \
         caller_id, request_id, execution_start, definition_snapshot, definition_digest, \
         input_redacted, status, channel, deadline_at, finished_at, draft, state_layer, \
         created_at) \
         VALUES ('space', 'x', 'script', 'x', 'session', 'x', 'r', now(), '{}', 'd', '{}', \
         'succeeded', 'test', now(), now(), true, $1, now() - interval '1 minute')",
        [layer.into()],
    ))
    .await?;
    Ok(())
}

/// The id of the pending version of the space script `slug`.
async fn version_of(stores: &Stores, slug: &str) -> Result<Uuid> {
    versioning::change_sets(stores)
        .await?
        .into_iter()
        .flat_map(|s| s.entries)
        .find(|e| e.pending.slug.as_str() == slug)
        .map(|e| e.pending.id)
        .context("no pending version")
}
