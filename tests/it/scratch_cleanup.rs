//! Issue #34: a scratch database is dropped when its test ends, also on panic, and what a dead
//! run left behind is swept when the next run starts — never what a live (concurrent) run owns.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use switchyard::db;
use uuid::Uuid;

use crate::common::{ScratchDb, scratch, scratch_owner, template, with_db_name};

fn base_url() -> Result<String> {
    std::env::var("TEST_DATABASE_URL").context("TEST_DATABASE_URL is required")
}

fn admin_url() -> Result<String> {
    with_db_name(&base_url()?, "postgres")
}

async fn exists(admin: &DatabaseConnection, name: &str) -> Result<bool> {
    Ok(template::state(admin, name).await?.is_some())
}

/// Polls for what a sweep must drop: a concurrent sweep (another test, another process) may hold
/// the dead owner's lock just when ours tries it, and then skips it this once.
const POLLS: usize = 50;
const POLL_EVERY: Duration = Duration::from_millis(100);

/// Sweeps until `name` is gone (whoever dropped it); `false` if it never went.
async fn swept(admin_url: &str, admin: &DatabaseConnection, name: &str) -> Result<bool> {
    for _ in 0..POLLS {
        scratch::sweep(admin_url).await?;
        if !exists(admin, name).await? {
            return Ok(true);
        }
        tokio::time::sleep(POLL_EVERY).await;
    }
    Ok(false)
}

/// Sweeps stale templates until `name` is gone (whoever dropped it). If it stays, every sweep
/// must have been skipped for a legacy scratch database that still exists — another run's, or
/// the one [`a_dead_runs_databases_are_swept_a_live_runs_are_not`] holds for a moment.
async fn template_swept(admin: &DatabaseConnection, current: &str, name: &str) -> Result<()> {
    for _ in 0..POLLS {
        template::sweep_stale(admin, current).await?;
        if !exists(admin, name).await? {
            return Ok(());
        }
        tokio::time::sleep(POLL_EVERY).await;
    }
    let legacy = template::legacy_databases(admin).await?;
    assert!(
        !legacy.is_empty(),
        "{name} survived the sweep with no legacy database to stop it"
    );
    eprintln!("note: {name} kept: legacy scratch databases exist ({legacy:?})");
    Ok(())
}

async fn create(admin: &DatabaseConnection, name: &str) -> Result<()> {
    scratch::exec(admin, &format!(r#"CREATE DATABASE "{name}""#)).await
}

/// A session ([`db::connect_session`]) holding the owner lock of `owner`: a live test run.
async fn live_owner(admin_url: &str, owner: i32) -> Result<DatabaseConnection> {
    let session = db::connect_session(admin_url).await?;
    let class = scratch::OWNER_LOCK_CLASS;
    scratch::exec(
        &session,
        &format!("SELECT pg_advisory_lock({class}, {owner})"),
    )
    .await?;
    Ok(session)
}

async fn backend_pid(session: &DatabaseConnection) -> Result<i32> {
    session
        .query_one(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT pg_backend_pid() AS pid",
        ))
        .await?
        .context("pg_backend_pid returned no row")?
        .try_get::<i32>("", "pid")
        .context("reading pg_backend_pid")
}

/// Closes `session` and waits until Postgres has reaped its backend: a closed client's locks and
/// `pg_stat_activity` row outlive `close()` by a moment.
async fn close_and_reap(admin: &DatabaseConnection, session: DatabaseConnection) -> Result<()> {
    let pid = backend_pid(&session).await?;
    session.close().await?;
    for _ in 0..100 {
        let alive = admin
            .query_one(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT 1 AS one FROM pg_stat_activity WHERE pid = $1",
                [pid.into()],
            ))
            .await?
            .is_some();
        if !alive {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    bail!("backend {pid} outlived its closed session by 5 s")
}

#[tokio::test]
async fn a_dead_runs_databases_are_swept_a_live_runs_are_not() -> Result<()> {
    let admin_url = admin_url()?;
    // This process's own scratch database: its owner (us) is alive.
    let own = ScratchDb::create().await?;
    let admin = db::connect_session(&admin_url).await?;

    // A concurrent run: alive as long as the session holding its owner lock is.
    let (dead, live) = (scratch::random_key(), scratch::random_key());
    let concurrent = live_owner(&admin_url, live).await?;

    let dead_db = scratch::name(scratch::IT_PREFIX, dead);
    let dead_store_db = scratch::name(scratch::STORE_PREFIX, dead);
    let live_db = scratch::name(scratch::STORE_PREFIX, live);
    // A name of the old scheme carries no owner: only `make test-db-clean` removes it. The guard
    // drops it however this test ends.
    let legacy_db = format!("switchyard_test_{}", Uuid::new_v4().simple());
    create(&admin, &legacy_db).await?;
    let legacy = scratch::Guard::new(admin_url.clone(), legacy_db.clone());
    for name in [&dead_db, &dead_store_db, &live_db] {
        create(&admin, name).await?;
    }

    // A concurrent sweep (another test, another process) may beat ours to the dead ones: either
    // way they go.
    assert!(
        swept(&admin_url, &admin, &dead_db).await?,
        "{dead_db} survived"
    );
    assert!(
        swept(&admin_url, &admin, &dead_store_db).await?,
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
    close_and_reap(&admin, concurrent).await?;
    assert!(
        swept(&admin_url, &admin, &live_db).await?,
        "{live_db} outlived its owner"
    );

    legacy.release().await?;
    admin.close().await?;
    own.teardown().await
}

#[tokio::test]
async fn a_dead_owners_database_is_kept_while_a_client_is_connected() -> Result<()> {
    let admin_url = admin_url()?;
    let admin = db::connect_session(&admin_url).await?;
    // Created under a live owner, so no concurrent sweep takes it before the client connects.
    let owner_key = scratch::random_key();
    let owner = live_owner(&admin_url, owner_key).await?;
    let name = scratch::name(scratch::IT_PREFIX, owner_key);
    create(&admin, &name).await?;
    let guard = scratch::Guard::new(admin_url.clone(), name.clone());
    let client = db::connect_session(&with_db_name(&base_url()?, &name)?).await?;

    // The owner lock is lost while the run's client is still connected: the second proof holds.
    close_and_reap(&admin, owner).await?;
    scratch::sweep(&admin_url).await?;
    assert!(
        exists(&admin, &name).await?,
        "{name} was dropped under a connected client"
    );

    close_and_reap(&admin, client).await?;
    assert!(
        swept(&admin_url, &admin, &name).await?,
        "{name} outlived its owner and its last client"
    );

    guard.release().await?;
    admin.close().await?;
    Ok(())
}

#[tokio::test]
async fn the_owner_session_never_idles_out_and_a_lost_one_is_seen() -> Result<()> {
    let admin_url = admin_url()?;
    let admin = db::connect_session(&admin_url).await?;
    let mut session = scratch_owner::connect_session(&admin_url).await?;
    for setting in [
        "statement_timeout",
        "lock_timeout",
        "idle_session_timeout",
        "idle_in_transaction_session_timeout",
    ] {
        let value: String = sea_orm::sqlx::query_scalar(&format!("SHOW {setting}"))
            .fetch_one(&mut session)
            .await?;
        assert_eq!(value, "0", "{setting} on the owner session");
    }

    let key = scratch::random_key();
    let class = scratch::OWNER_LOCK_CLASS;
    assert!(!scratch_owner::holds_owner_lock(&mut session, key).await?);
    let pid: i32 = sea_orm::sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut session)
        .await?;
    sea_orm::sqlx::query("SELECT pg_advisory_lock($1, $2)")
        .bind(class)
        .bind(key)
        .execute(&mut session)
        .await?;
    assert!(scratch_owner::holds_owner_lock(&mut session, key).await?);

    // The backend dies under the process (a terminate, a network drop): the check must not pass
    // on a reconnected session without the lock — the raw connection does not reconnect at all —
    // and the watchdog must read the failure as a lost session. The timeout waits for the exit.
    scratch::exec(&admin, &format!("SELECT pg_terminate_backend({pid}, 5000)")).await?;
    match scratch_owner::holds_owner_lock(&mut session, key).await {
        Ok(held) => assert!(!held, "a terminated owner session still reports the lock"),
        Err(e) => assert!(
            scratch_owner::connection_lost(&e)
                || sea_orm::sqlx::Connection::ping(&mut session).await.is_err(),
            "a terminated owner session reads as a passing failure: {e}"
        ),
    }

    admin.close().await?;
    Ok(())
}

#[tokio::test]
async fn a_stale_marked_template_is_dropped_only_once_nobody_uses_it() -> Result<()> {
    let admin_url = admin_url()?;
    let current = template::name(&base_url()?).await?;
    let admin = db::connect_session(&admin_url).await?;
    let fingerprint = || Uuid::new_v4().simple().to_string()[..16].to_owned();
    let guarded = |name: &String| scratch::Guard::new(admin_url.clone(), name.clone());

    // A run of code from before #34 (no owner, no use lock): while its database exists, no
    // template is swept — it may be cloning a marked template of its own fingerprint unseen.
    let legacy_db = format!("switchyard_test_{}", Uuid::new_v4().simple());
    create(&admin, &legacy_db).await?;
    let legacy = guarded(&legacy_db);

    // Plain databases named and marked like templates (a sweep does not tell them apart), so
    // their guards can drop them however this test ends. Each is complete before it is marked —
    // only then may any sweep see it — and `used` is in use before that, too.
    let (unused, used) = (
        format!("switchyard_tpl_{}", fingerprint()),
        format!("switchyard_tpl_{}", fingerprint()),
    );
    let (unused_guard, used_guard) = (guarded(&unused), guarded(&used));
    // Another checkout's run cloning from `used`: it holds that template's use lock, shared.
    let user = db::connect_session(&admin_url).await?;
    let key = template::template_key(&used).context("a template name")?;
    let class = template::TEMPLATE_USE_CLASS;
    scratch::exec(
        &user,
        &format!("SELECT pg_advisory_lock_shared({class}, {key})"),
    )
    .await?;
    for name in [&unused, &used] {
        create(&admin, name).await?;
        template::mark(&admin, name).await?;
    }
    // Built by code from before #34, which clones without the use lock: never swept.
    let unmarked = format!("switchyard_tpl_{}", fingerprint());
    create(&admin, &unmarked).await?;
    let unmarked_guard = guarded(&unmarked);

    // Without the build lock `ensure` sweeps under: a template being built is safe anyway, as
    // its builder takes its use lock (shared) before the build lock and keeps it.
    assert_eq!(
        template::sweep_stale(&admin, &current).await?,
        Vec::<String>::new()
    );
    assert!(
        exists(&admin, &unused).await?,
        "{unused} was dropped while {legacy_db} exists"
    );

    legacy.release().await?;
    template_swept(&admin, &current, &unused).await?;
    for (name, why) in [
        (&used, "while in use"),
        (&current, "though current"),
        (&unmarked, "though unmarked"),
    ] {
        assert!(exists(&admin, name).await?, "{name} was dropped {why}");
    }

    close_and_reap(&admin, user).await?;
    template_swept(&admin, &current, &used).await?;
    assert!(
        exists(&admin, &unmarked).await?,
        "the unmarked {unmarked} was dropped"
    );
    for guard in [unused_guard, used_guard, unmarked_guard] {
        guard.release().await?;
    }
    admin.close().await?;
    Ok(())
}

#[tokio::test]
async fn a_template_whose_drop_fails_stays_a_template() -> Result<()> {
    let admin_url = admin_url()?;
    let admin = db::connect_session(&admin_url).await?;
    // Unmarked, so no concurrent test's sweep judges it; connections stay allowed, so a client
    // can block the drop the way a clone in flight does.
    let name = format!(
        "switchyard_tpl_{}",
        &Uuid::new_v4().simple().to_string()[..16]
    );
    create(&admin, &name).await?;
    let guard = scratch::Guard::new(admin_url.clone(), name.clone());
    let is_template = format!(r#"ALTER DATABASE "{name}" WITH IS_TEMPLATE true"#);
    scratch::exec(&admin, &is_template).await?;
    let client = db::connect_session(&with_db_name(&base_url()?, &name)?).await?;

    assert!(
        template::drop_template(&admin, &name).await.is_err(),
        "{name} was dropped with a client connected"
    );
    assert_eq!(
        template::state(&admin, &name).await?,
        Some(true),
        "{name} is no longer a template after its drop failed"
    );

    close_and_reap(&admin, client).await?;
    template::drop_template(&admin, &name).await?;
    assert!(!exists(&admin, &name).await?, "{name} survived its drop");
    guard.release().await?;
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
