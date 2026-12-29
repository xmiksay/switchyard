//! Issue #34: a scratch database is dropped when its test ends, also on panic, and what a dead
//! run left behind is swept when the next run starts — never what a live (concurrent) run owns.

use anyhow::{Context, Result};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use switchyard::db;
use uuid::Uuid;

use crate::common::{ScratchDb, scratch, template, with_db_name};

fn admin_url() -> Result<String> {
    let base = std::env::var("TEST_DATABASE_URL").context("TEST_DATABASE_URL is required")?;
    with_db_name(&base, "postgres")
}

fn random_owner() -> i32 {
    i32::try_from(Uuid::new_v4().as_u128() & 0x7fff_ffff).expect("31 bits fit an i32")
}

async fn exists(admin: &DatabaseConnection, name: &str) -> Result<bool> {
    Ok(admin
        .query_one(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT 1 AS one FROM pg_database WHERE datname = $1",
            [name.into()],
        ))
        .await?
        .is_some())
}

async fn create(admin: &DatabaseConnection, name: &str) -> Result<()> {
    scratch::exec(admin, &format!(r#"CREATE DATABASE "{name}""#)).await
}

#[tokio::test]
async fn a_dead_runs_databases_are_swept_a_live_runs_are_not() -> Result<()> {
    let admin_url = admin_url()?;
    // This process's own scratch database: its owner (us) is alive.
    let own = ScratchDb::create().await?;
    let admin = db::connect_session(&admin_url).await?;

    // A concurrent run: alive as long as the session holding its owner lock is.
    let (dead, live) = (random_owner(), random_owner());
    let concurrent = db::connect_session(&admin_url).await?;
    let class = scratch::OWNER_LOCK_CLASS;
    scratch::exec(
        &concurrent,
        &format!("SELECT pg_advisory_lock({class}, {live})"),
    )
    .await?;

    let dead_db = scratch::name(scratch::IT_PREFIX, dead);
    let dead_store_db = scratch::name(scratch::STORE_PREFIX, dead);
    let live_db = scratch::name(scratch::STORE_PREFIX, live);
    // A name of the old scheme carries no owner: only `make test-db-clean` removes it.
    let legacy_db = format!("switchyard_test_{}", Uuid::new_v4().simple());
    for name in [&dead_db, &dead_store_db, &live_db, &legacy_db] {
        create(&admin, name).await?;
    }

    scratch::sweep(&admin_url).await?;

    // A concurrent process's startup sweep may have beaten ours to the dead ones: either way
    // they are gone.
    assert!(!exists(&admin, &dead_db).await?, "{dead_db} survived");
    assert!(
        !exists(&admin, &dead_store_db).await?,
        "{dead_store_db} survived"
    );
    assert!(
        exists(&admin, &live_db).await?,
        "a live run's {live_db} was dropped"
    );
    assert!(
        exists(&admin, &legacy_db).await?,
        "{legacy_db} has no owner to prove dead"
    );
    assert!(
        exists(&admin, own.name()).await?,
        "our own database was dropped"
    );

    // The concurrent run ends without cleaning up (killed): the next sweep takes its database.
    concurrent.close().await?;
    scratch::sweep(&admin_url).await?;
    assert!(
        !exists(&admin, &live_db).await?,
        "{live_db} outlived its owner"
    );

    scratch::exec(&admin, &format!(r#"DROP DATABASE "{legacy_db}""#)).await?;
    admin.close().await?;
    own.teardown().await
}

#[tokio::test]
async fn a_stale_template_is_dropped_only_once_nobody_uses_it() -> Result<()> {
    let admin_url = admin_url()?;
    let base = std::env::var("TEST_DATABASE_URL")?;
    let current = template::name(&base).await?;
    let admin = db::connect_session(&admin_url).await?;

    let fingerprint = || Uuid::new_v4().simple().to_string()[..16].to_owned();
    let (unused, used) = (
        format!("switchyard_tpl_{}", fingerprint()),
        format!("switchyard_tpl_{}", fingerprint()),
    );
    for name in [&unused, &used] {
        create(&admin, name).await?;
        scratch::exec(
            &admin,
            &format!(r#"ALTER DATABASE "{name}" WITH IS_TEMPLATE true ALLOW_CONNECTIONS false"#),
        )
        .await?;
    }
    // Another checkout's run cloning from `used`: it holds that template's use lock, shared.
    let user = db::connect_session(&admin_url).await?;
    let key = template::template_key(&used).context("a template name")?;
    let class = template::TEMPLATE_USE_CLASS;
    scratch::exec(
        &user,
        &format!("SELECT pg_advisory_lock_shared({class}, {key})"),
    )
    .await?;

    template::sweep_stale(&admin, &current).await?;
    assert!(!exists(&admin, &unused).await?, "{unused} survived");
    assert!(
        exists(&admin, &used).await?,
        "{used} was dropped while in use"
    );
    assert!(
        exists(&admin, &current).await?,
        "the current template was dropped"
    );

    user.close().await?;
    template::sweep_stale(&admin, &current).await?;
    assert!(
        !exists(&admin, &used).await?,
        "{used} outlived its last user"
    );
    admin.close().await?;
    Ok(())
}

#[tokio::test]
async fn a_panicking_tests_database_is_dropped() -> Result<()> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let test = tokio::spawn(async move {
        let db = ScratchDb::create().await.expect("scratch db");
        let _ = tx.send(db.name().to_owned());
        panic!("the test fails before its teardown");
    });
    let failed = test.await.expect_err("the task panics");
    assert!(failed.is_panic());
    let name = rx.await.context("the task sent its database's name")?;

    let admin = db::connect(&admin_url()?).await?;
    assert!(
        !exists(&admin, &name).await?,
        "{name} outlived its panicking test"
    );
    admin.close().await?;
    Ok(())
}
