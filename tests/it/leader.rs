//! The leader lock (Fáze H): one `serve` per database. A second instance does not get the lock
//! while the first holds it, gets it once the first is gone, and a leader whose session died
//! knows it lost the lock — and stops its dispatcher and scheduler at once.

use crate::common::ScratchDb;

use anyhow::Result;
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use switchyard::db::Leader;

#[tokio::test]
async fn a_second_instance_waits_until_the_first_is_gone() -> Result<()> {
    let db = ScratchDb::create().await?;
    let first = Leader::try_acquire(&db.url).await?.expect("a free lock");
    assert!(first.held().await);
    assert!(Leader::try_acquire(&db.url).await?.is_none());
    first.conn.close().await?;
    let second = Leader::try_acquire(&db.url)
        .await?
        .expect("freed with the first");
    assert!(second.held().await);
    second.conn.close().await?;
    db.teardown().await
}

#[tokio::test]
async fn a_terminated_session_no_longer_holds_the_lock() -> Result<()> {
    let db = ScratchDb::create().await?;
    let leader = Leader::try_acquire(&db.url).await?.expect("a free lock");
    let pid = leader
        .conn
        .query_one(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT pg_backend_pid() AS pid",
        ))
        .await?
        .expect("a row")
        .try_get::<i32>("", "pid")?;
    db.conn
        .execute(Statement::from_string(
            DatabaseBackend::Postgres,
            format!("SELECT pg_terminate_backend({pid})"),
        ))
        .await?;
    assert!(
        !leader.held().await,
        "the pool reconnected without the lock"
    );
    // Whoever comes next takes over.
    let next = Leader::try_acquire(&db.url)
        .await?
        .expect("the lock is free");
    next.conn.close().await?;
    leader.conn.close().await?;
    db.teardown().await
}

#[tokio::test]
async fn losing_the_lock_shuts_the_server_down() -> Result<()> {
    let db = ScratchDb::create().await?;
    let leader = std::sync::Arc::new(Leader::try_acquire(&db.url).await?.expect("a free lock"));
    let state = db
        .app_state(switchyard::config::Config::for_tests())
        .with_leader(leader.clone());
    let stop = state.shutdown.clone();
    let dispatcher = switchyard::server::triggers::dispatcher::spawn(state.clone());
    let scheduler = switchyard::server::triggers::scheduler::spawn(state.clone());
    let supervisor = switchyard::server::runs_supervisor::spawn(
        state,
        vec![dispatcher.abort_handle(), scheduler.abort_handle()],
    );
    db.conn
        .execute(Statement::from_string(
            DatabaseBackend::Postgres,
            format!(
                "SELECT pg_terminate_backend(pid) FROM pg_locks \
                 WHERE locktype = 'advisory' AND objid = {} AND pid <> pg_backend_pid() \
                 AND database = (SELECT oid FROM pg_database WHERE datname = current_database())",
                switchyard::db::LEADER_LOCK_KEY & 0xffff_ffff
            ),
        ))
        .await?;
    tokio::time::timeout(std::time::Duration::from_secs(20), stop.notified()).await?;
    supervisor.await?;
    // Stopped by the supervisor itself, before `serve` drains a single request.
    let wait = std::time::Duration::from_secs(1);
    let dispatched = tokio::time::timeout(wait, dispatcher).await?;
    assert!(
        dispatched.is_err_and(|e| e.is_cancelled()),
        "the dispatcher stopped"
    );
    let scheduled = tokio::time::timeout(wait, scheduler).await?;
    assert!(
        scheduled.is_err_and(|e| e.is_cancelled()),
        "the scheduler stopped"
    );
    drop(leader);
    db.teardown().await
}
