//! The `state_*` host functions end to end: a script, the bridge, the run's budgets and a scratch
//! Postgres behind `StateStore`. Skipped when `TEST_DATABASE_URL` is unset.

use std::time::Duration;

use serde_json::json;
use switchyard::model::{Budgets, Scope, StateLimits};
use switchyard::script::StateAccess;
use switchyard::store::StateStore;
use uuid::Uuid;

use crate::common::ScratchDb;
use crate::fixture::{Fixture, harness::slug};
use crate::support::{plan_with_script, run_with_state, script_def};

async fn eval(
    db: &ScratchDb,
    owner: Uuid,
    limits: StateLimits,
    budgets: Budgets,
    source: &str,
) -> serde_json::Value {
    let f = Fixture::start().await;
    let script_slug = slug("demo-script");
    let mut plan = plan_with_script(&f, &script_slug);
    plan.scope = Scope::User(owner);
    let access = StateAccess {
        store: StateStore::new(db.conn.clone()),
        scope: Scope::User(owner),
        layer: None,
        limits,
    };
    run_with_state(
        &plan,
        budgets,
        &script_slug,
        &script_def(source),
        Some(access),
    )
    .await
    .expect("script succeeds")
}

#[tokio::test]
async fn set_get_cas_and_delete_round_trip_through_a_script() -> anyhow::Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let owner = db.create_user().await?;
    let src = r#"
        let missing = state_get("seen", "ids").await?;
        let created = state_cas("seen", "ids", 0, [1], #{}).await?;
        let again = state_cas("seen", "ids", 0, [2], #{}).await?;
        let cur = state_get("seen", "ids").await?;
        let updated = state_cas("seen", "ids", cur.version, [1, 2], #{ttl: 3600}).await?;
        let v = state_set("seen", "other", #{a: 1}, #{ttl: hours(1)}).await?;
        let gone = state_delete("seen", "other").await?;
        #{missing, created, again, cur, updated, v, gone, last: state_get("seen", "ids").await?}
    "#;
    let out = eval(&db, owner, StateLimits::default(), Budgets::default(), src).await;
    assert_eq!(
        out,
        json!({
            "missing": null, "created": true, "again": false,
            "cur": {"value": [1], "version": 1},
            // Versions come from one sequence per database, so "other" gets the third.
            "updated": true, "v": 3, "gone": true,
            "last": {"value": [1, 2], "version": 2},
        })
    );
    db.teardown().await
}

#[tokio::test]
async fn a_hash_entry_cannot_be_read_only_compared() -> anyhow::Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let owner = db.create_user().await?;
    let src = r#"
        state_set("auth", "pin", "1234", #{mode: "hash"}).await?;
        let read = match state_get("auth", "pin").await { Ok(_) => "readable", Err(e) => e.kind };
        #{
            read,
            right: state_compare("auth", "pin", "1234").await?,
            wrong: state_compare("auth", "pin", "0000").await?,
            missing: state_compare("auth", "nope", "1234").await?,
        }
    "#;
    let out = eval(&db, owner, StateLimits::default(), Budgets::default(), src).await;
    assert_eq!(
        out,
        json!({"read": "hash_not_readable", "right": true, "wrong": false, "missing": false})
    );
    db.teardown().await
}

#[tokio::test]
async fn scripts_of_different_owners_are_separated() -> anyhow::Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let (a, b) = (db.create_user().await?, db.create_user().await?);
    let write = r#"state_set("ns", "k", "mine", #{}).await?"#;
    let read = r#"state_get("ns", "k").await?"#;
    eval(&db, a, StateLimits::default(), Budgets::default(), write).await;
    assert_eq!(
        eval(&db, b, StateLimits::default(), Budgets::default(), read).await,
        json!(null)
    );
    assert_eq!(
        eval(&db, a, StateLimits::default(), Budgets::default(), read).await,
        json!({"value": "mine", "version": 1})
    );
    db.teardown().await
}

#[tokio::test]
async fn limits_are_enforced_as_errs_a_script_can_see() -> anyhow::Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let owner = db.create_user().await?;
    let limits = StateLimits {
        max_value_bytes: 16,
        max_keys: 1,
        // The hash-mode write below spends one of these, leaving one compare.
        max_compares: 2,
    };
    let src = r#"
        fn kind(r) { match r { Ok(_) => "ok", Err(e) => e.kind } }
        state_set("auth", "pin", "1", #{mode: "hash"}).await?;
        #{
            big: kind(state_set("ns", "big", "xxxxxxxxxxxxxxxxxxxxxxxx", #{}).await),
            keys: kind(state_set("ns", "second", 1, #{}).await),
            first_compare: kind(state_compare("auth", "pin", "1").await),
            second_compare: kind(state_compare("auth", "pin", "1").await),
            bad_opt: kind(state_set("auth", "pin", 1, #{colour: "red"}).await),
            hash_not_string: kind(state_set("auth", "pin", 1, #{mode: "hash"}).await),
            empty_ns: kind(state_get("", "k").await),
        }
    "#;
    let out = eval(&db, owner, limits, Budgets::default(), src).await;
    assert_eq!(
        out,
        json!({
            "big": "value_too_large", "keys": "key_limit",
            "first_compare": "ok", "second_compare": "compare_limit",
            "bad_opt": "invalid_argument", "hash_not_string": "invalid_argument",
            "empty_ns": "invalid_argument",
        })
    );
    db.teardown().await
}

#[tokio::test]
async fn hash_mode_writes_count_against_the_argon2_limit() -> anyhow::Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let owner = db.create_user().await?;
    let limits = StateLimits {
        max_compares: 3,
        ..StateLimits::default()
    };
    // A value write does not count; the three hash-mode writes do, and every argon2id operation
    // after them — set, cas or compare — is refused before any KDF runs.
    let src = r#"
        fn kind(r) { match r { Ok(_) => "ok", Err(e) => e.kind } }
        #{
            value: kind(state_set("auth", "plain", 1, #{}).await),
            first: kind(state_set("auth", "pin", "1", #{mode: "hash"}).await),
            second: kind(state_set("auth", "pin", "2", #{mode: "hash"}).await),
            third: kind(state_cas("auth", "pin2", 0, "3", #{mode: "hash"}).await),
            fourth: kind(state_set("auth", "pin", "4", #{mode: "hash"}).await),
            cas: kind(state_cas("auth", "pin", 1, "5", #{mode: "hash"}).await),
            compare: kind(state_compare("auth", "pin", "2").await),
        }
    "#;
    let out = eval(&db, owner, limits, Budgets::default(), src).await;
    assert_eq!(
        out,
        json!({
            "value": "ok", "first": "ok", "second": "ok", "third": "ok",
            "fourth": "compare_limit", "cas": "compare_limit", "compare": "compare_limit",
        })
    );
    db.teardown().await
}

#[tokio::test]
async fn every_state_operation_counts_against_the_call_budget() -> anyhow::Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let owner = db.create_user().await?;
    let budgets = Budgets {
        max_calls: Some(2),
        wall_clock: Some(Duration::from_secs(30)),
        ..Budgets::default()
    };
    let src = r#"
        state_set("ns", "k", 1, #{}).await?;
        state_get("ns", "k").await?;
        match state_get("ns", "k").await { Ok(_) => "ok", Err(e) => e.kind }
    "#;
    let out = eval(&db, owner, StateLimits::default(), budgets, src).await;
    assert_eq!(out, json!("budget_exceeded"));
    db.teardown().await
}
