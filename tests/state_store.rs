//! `StateStore` against a scratch Postgres (skipped when `TEST_DATABASE_URL` is unset): owner
//! separation, TTL, compare-and-swap under concurrency (creation included, and racing a delete), hash entries, the
//! key limit, and versions never repeating after a delete or purge. The script-facing half (`state_*` host functions) is covered in
//! `tests/script/state_tests.rs`.

mod common;

use std::sync::Arc;

use anyhow::Result;
use sea_orm::{ConnectionTrait, Statement};
use serde_json::json;

use common::ScratchDb;
use switchyard::model::{Scope, StateCompareOutcome, StateMode, StateWrite, StateWriteOutcome};
use switchyard::store::StateStore;

const KEYS: u64 = 100;

fn value(v: serde_json::Value) -> StateWrite {
    StateWrite::Value(v)
}

#[tokio::test]
async fn owners_never_see_each_others_state() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let (a, b) = (db.create_user().await?, db.create_user().await?);
    let store = StateStore::new(db.conn.clone());

    assert_eq!(
        store
            .set(Scope::User(a), "ns", "k", value(json!(1)), None, KEYS)
            .await?,
        StateWriteOutcome::Written(1)
    );
    assert_eq!(store.get(Scope::User(b), "ns", "k").await?, None);
    assert!(!store.delete(Scope::User(b), "ns", "k").await?);
    store
        .set(Scope::User(b), "ns", "k", value(json!(2)), None, KEYS)
        .await?;

    let entry = store
        .get(Scope::User(a), "ns", "k")
        .await?
        .expect("a's entry survives");
    assert_eq!((entry.value, entry.version), (Some(json!(1)), 1));
    assert_eq!(
        store
            .get(Scope::User(b), "ns", "k")
            .await?
            .and_then(|e| e.value),
        Some(json!(2))
    );

    db.teardown().await
}

#[tokio::test]
async fn an_expired_entry_is_invisible_revivable_and_purged() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let owner = Scope::User(db.create_user().await?);
    let store = StateStore::new(db.conn.clone());

    let StateWriteOutcome::Written(first) = store
        .set(owner, "ns", "short", value(json!("x")), Some(60_000), KEYS)
        .await?
    else {
        anyhow::bail!("the first write must succeed");
    };
    store
        .set(
            owner,
            "ns",
            "pin",
            StateWrite::Hash("1234".into()),
            Some(60_000),
            KEYS,
        )
        .await?;
    store
        .set(owner, "ns", "forever", value(json!("y")), None, KEYS)
        .await?;
    assert!(store.get(owner, "ns", "short").await?.is_some());

    // Age the two TTL'd rows past their expiry instead of sleeping through a real TTL.
    db.conn
        .execute(Statement::from_string(
            db.conn.get_database_backend(),
            "UPDATE state_entries SET expires_at = now() - interval '1 second' \
             WHERE expires_at IS NOT NULL",
        ))
        .await?;

    assert_eq!(store.get(owner, "ns", "short").await?, None);
    assert_eq!(
        store.compare(owner, "ns", "pin", "1234").await?,
        StateCompareOutcome::Missing
    );
    // Expired counts as absent for "create only if absent", and the version keeps counting up.
    let revived = store
        .cas(owner, "ns", "short", 0, value(json!("z")), None, KEYS)
        .await?;
    assert!(matches!(revived, StateWriteOutcome::Written(v) if v > first));

    assert_eq!(
        store.purge_expired().await?,
        1,
        "only the expired pin row is left to purge"
    );
    assert!(store.get(owner, "ns", "forever").await?.is_some());
    assert_eq!(
        store.get(owner, "ns", "short").await?.and_then(|e| e.value),
        Some(json!("z"))
    );

    db.teardown().await
}

#[tokio::test]
async fn concurrent_cas_lets_exactly_one_writer_win_including_creation() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let owner = Scope::User(db.create_user().await?);
    let store = Arc::new(StateStore::new(db.conn.clone()));

    let race = |expected: i64| {
        let store = Arc::clone(&store);
        async move {
            let tasks: Vec<_> = (0..8)
                .map(|i| {
                    let store = Arc::clone(&store);
                    tokio::spawn(async move {
                        store
                            .cas(
                                owner,
                                "ns",
                                "counter",
                                expected,
                                value(json!(i)),
                                None,
                                KEYS,
                            )
                            .await
                    })
                })
                .collect();
            let mut wins = 0;
            for t in tasks {
                if matches!(t.await??, StateWriteOutcome::Written(_)) {
                    wins += 1;
                }
            }
            anyhow::Ok(wins)
        }
    };

    assert_eq!(race(0).await?, 1, "exactly one creation wins");
    assert_eq!(race(1).await?, 1, "exactly one update from version 1 wins");
    assert_eq!(race(1).await?, 0, "a stale version never wins");
    assert_eq!(
        store.get(owner, "ns", "counter").await?.map(|e| e.version),
        Some(2)
    );

    db.teardown().await
}

#[tokio::test]
async fn a_delete_racing_a_cas_never_lets_the_key_come_back() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let owner = Scope::User(db.create_user().await?);
    let store = Arc::new(StateStore::new(db.conn.clone()));

    // Either serial order ends with the key absent: delete-then-cas loses the cas, and
    // cas-then-delete removes what the cas wrote. Many rounds give the interleaving a chance.
    for round in 0..40 {
        let key = format!("lease-{round}");
        let StateWriteOutcome::Written(v) = store
            .set(owner, "ns", &key, value(json!(0)), None, KEYS)
            .await?
        else {
            anyhow::bail!("seeding {key} must succeed");
        };
        let (s1, s2) = (Arc::clone(&store), Arc::clone(&store));
        let (k1, k2) = (key.clone(), key.clone());
        let del = tokio::spawn(async move { s1.delete(owner, "ns", &k1).await });
        let cas = tokio::spawn(async move {
            s2.cas(owner, "ns", &k2, v, value(json!(1)), None, KEYS)
                .await
        });
        assert!(del.await??, "the delete always removes a live entry");
        cas.await??;
        assert_eq!(store.get(owner, "ns", &key).await?, None, "round {round}");
    }

    db.teardown().await
}

#[tokio::test]
async fn a_hash_entry_is_compared_but_never_read_back() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let owner = Scope::User(db.create_user().await?);
    let store = StateStore::new(db.conn.clone());

    store
        .set(
            owner,
            "auth",
            "pin",
            StateWrite::Hash("1234".into()),
            None,
            KEYS,
        )
        .await?;
    let entry = store.get(owner, "auth", "pin").await?.expect("exists");
    assert_eq!((entry.mode, entry.value), (StateMode::Hash, None));
    assert_eq!(
        store.compare(owner, "auth", "pin", "1234").await?,
        StateCompareOutcome::Match
    );
    assert_eq!(
        store.compare(owner, "auth", "pin", "0000").await?,
        StateCompareOutcome::NoMatch
    );

    let raw = db
        .conn
        .query_one(Statement::from_string(
            db.conn.get_database_backend(),
            "SELECT hash FROM state_entries WHERE key = 'pin'",
        ))
        .await?
        .expect("row");
    let stored: String = raw.try_get("", "hash")?;
    assert!(stored.starts_with("$argon2id$") && !stored.contains("1234"));

    store
        .set(owner, "auth", "plain", value(json!("1234")), None, KEYS)
        .await?;
    assert_eq!(
        store.compare(owner, "auth", "plain", "1234").await?,
        StateCompareOutcome::NotHash
    );

    db.teardown().await
}

#[tokio::test]
async fn the_key_limit_refuses_new_keys_but_not_overwrites() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let (owner, other) = (db.create_user().await?, db.create_user().await?);
    let store = StateStore::new(db.conn.clone());

    store
        .set(Scope::User(owner), "ns", "a", value(json!(1)), None, 2)
        .await?;
    store
        .set(Scope::User(owner), "ns", "b", value(json!(1)), None, 2)
        .await?;
    assert_eq!(
        store
            .set(Scope::User(owner), "ns", "c", value(json!(1)), None, 2)
            .await?,
        StateWriteOutcome::KeyLimit
    );
    assert_eq!(
        store
            .cas(Scope::User(owner), "ns", "c", 0, value(json!(1)), None, 2)
            .await?,
        StateWriteOutcome::KeyLimit
    );
    assert!(matches!(
        store
            .set(Scope::User(owner), "ns", "a", value(json!(2)), None, 2)
            .await?,
        StateWriteOutcome::Written(_)
    ));
    // The limit is per owner.
    assert!(matches!(
        store
            .set(Scope::User(other), "ns", "c", value(json!(1)), None, 2)
            .await?,
        StateWriteOutcome::Written(_)
    ));
    assert!(store.delete(Scope::User(owner), "ns", "b").await?);
    assert!(matches!(
        store
            .set(Scope::User(owner), "ns", "c", value(json!(1)), None, 2)
            .await?,
        StateWriteOutcome::Written(_)
    ));

    db.teardown().await
}

#[tokio::test]
async fn a_stale_version_never_matches_a_recreated_entry() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let owner = Scope::User(db.create_user().await?);
    let store = StateStore::new(db.conn.clone());

    // Recreated through `delete`, then through an expiry and the retention purge.
    for purge in [false, true] {
        let ttl = purge.then_some(60_000);
        store
            .set(owner, "ns", "k", value(json!("old")), ttl, KEYS)
            .await?;
        let stale = store.get(owner, "ns", "k").await?.expect("exists").version;
        if purge {
            db.conn
                .execute(Statement::from_string(
                    db.conn.get_database_backend(),
                    "UPDATE state_entries SET expires_at = now() - interval '1 second'",
                ))
                .await?;
            assert_eq!(store.purge_expired().await?, 1);
        } else {
            assert!(store.delete(owner, "ns", "k").await?);
        }
        let StateWriteOutcome::Written(fresh) = store
            .cas(owner, "ns", "k", 0, value(json!("new")), None, KEYS)
            .await?
        else {
            anyhow::bail!("recreating the key must succeed");
        };
        assert_ne!(fresh, stale, "purge = {purge}");
        assert_eq!(
            store
                .cas(owner, "ns", "k", stale, value(json!("lost")), None, KEYS)
                .await?,
            StateWriteOutcome::VersionMismatch,
            "purge = {purge}"
        );
        assert_eq!(
            store.get(owner, "ns", "k").await?.and_then(|e| e.value),
            Some(json!("new"))
        );
        assert!(store.delete(owner, "ns", "k").await?);
    }

    db.teardown().await
}
