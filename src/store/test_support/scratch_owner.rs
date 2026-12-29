//! The per-process owner lock of the scratch databases (`scratch`), shared like it by the crate's
//! unit tests and `tests/it/common` (`#[path]`).
//!
//! Before it creates any database, a test process takes the session advisory lock
//! `(OWNER_LOCK_CLASS, owner)` on a connection of its own that lives as long as the process.
//! Postgres releases that lock when the connection dies with the process, which is what lets
//! another run's [`scratch::sweep`] prove an owner gone. The converse must hold too: while the
//! process lives, the lock must stay held. So the connection is one raw `PgConnection`, never a
//! pool (a pool would silently reconnect without the lock), the server is told never to end it
//! for idleness or a timeout, and a watchdog checks every [`PING_EVERY`] that the session still
//! holds the lock — if it does not, or the connection is gone, the process aborts rather than let
//! a sweep take its live databases.

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use sea_orm::sqlx::{self, Connection as _, PgConnection, postgres::PgConnectOptions};
use tokio::sync::{OnceCell, mpsc, oneshot};
use tokio::time::timeout;

use super::scratch::{self, OWNER_LOCK_CLASS};

/// How often the owner thread checks that its session still holds the owner lock.
const PING_EVERY: Duration = Duration::from_secs(1);
/// How long one lock check (or its ping) may take before the session counts as lost. A dead
/// backend or a reset socket fails the check at once; this only catches a check that hangs (a
/// half-open socket, which no error reports while a reply is awaited). Generous on purpose: a
/// slow reply from a loaded machine must not abort a healthy run.
const CHECK_TIMEOUT: Duration = Duration::from_secs(60);
/// Fresh keys tried before giving up, should a random key already be someone's.
const KEY_ATTEMPTS: usize = 16;

type Command = (String, oneshot::Sender<Result<()>>);

struct Owner {
    key: i32,
    session: mpsc::UnboundedSender<Command>,
}

static OWNER: OnceCell<Owner> = OnceCell::const_new();

/// This process's owner key. The first call registers it (the lock, on a connection kept by a
/// thread of its own, since every `#[tokio::test]` has a runtime that ends with the test) and
/// starts sweeping what dead runs left behind, on a detached thread nothing waits for.
pub(crate) async fn owner(admin_url: &str) -> Result<i32> {
    Ok(registered(admin_url).await?.key)
}

/// Runs `sql` on the owner's session, so whatever lock it takes is held for the process's life.
// Only `tests/it` (the template's use lock) needs it.
#[allow(dead_code)]
pub(crate) async fn on_owner_session(admin_url: &str, sql: String) -> Result<()> {
    let (tx, rx) = oneshot::channel();
    registered(admin_url)
        .await?
        .session
        .send((sql, tx))
        .map_err(|_| anyhow!("the scratch owner session is gone"))?;
    rx.await.context("the scratch owner session is gone")?
}

async fn registered(admin_url: &str) -> Result<&'static Owner> {
    OWNER
        .get_or_try_init(|| async {
            let owner = register(admin_url.to_owned()).await?;
            sweep_detached(admin_url.to_owned());
            Ok(owner)
        })
        .await
}

/// [`scratch::sweep`] on a thread and runtime of its own, so no test waits for it. Safe beside
/// this process's tests: its own databases carry its live owner key. Should the process exit
/// first, the next run's sweep finishes the job.
fn sweep_detached(admin_url: String) {
    let spawned = std::thread::Builder::new()
        .name("scratch-db-sweep".into())
        .spawn(move || {
            let swept = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(anyhow::Error::from)
                .and_then(|rt| rt.block_on(scratch::sweep(&admin_url)));
            match swept {
                Ok(dropped) if !dropped.is_empty() => scratch::note(format!(
                    "dropped {} scratch database(s) left behind by dead test runs",
                    dropped.len()
                )),
                Ok(_) => {}
                Err(e) => scratch::note(format!(
                    "warning: sweeping leftover scratch databases failed: {e:#}"
                )),
            }
        });
    if let Err(e) = spawned {
        scratch::note(format!(
            "warning: no thread to sweep leftover scratch databases: {e}"
        ));
    }
}

async fn register(admin_url: String) -> Result<Owner> {
    let (ready_tx, ready_rx) = oneshot::channel::<Result<i32>>();
    let (session, commands) = mpsc::unbounded_channel::<Command>();
    std::thread::Builder::new()
        .name("scratch-db-owner".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = ready_tx.send(Err(e.into()));
                    return;
                }
            };
            rt.block_on(async move {
                let (conn, key) = match lock_owner(&admin_url).await {
                    Ok(locked) => locked,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                let _ = ready_tx.send(Ok(key));
                serve(conn, key, commands).await;
            });
        })
        .context("spawning the scratch owner thread")?;
    let key = ready_rx
        .await
        .context("the scratch owner thread died before registering")??;
    Ok(Owner { key, session })
}

/// Connects the owner session and takes a free owner key: `pg_try_advisory_lock`, never the
/// blocking `pg_advisory_lock`, so a key someone already holds costs a retry, not a hang.
async fn lock_owner(admin_url: &str) -> Result<(PgConnection, i32)> {
    let mut conn = connect_session(admin_url).await?;
    for _ in 0..KEY_ATTEMPTS {
        let key = scratch::random_key();
        let got: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1, $2)")
            .bind(OWNER_LOCK_CLASS)
            .bind(key)
            .fetch_one(&mut conn)
            .await
            .context("taking the scratch owner lock")?;
        if got {
            return Ok((conn, key));
        }
    }
    bail!("no free scratch owner key after {KEY_ATTEMPTS} attempts")
}

/// One raw session the server never ends for idleness, and whose statements never time out (a
/// template's use lock may wait for a sweep to finish with it). Unlike a pool it never reconnects behind our
/// back: once lost it stays lost, and [`holds_owner_lock`] says so.
pub(crate) async fn connect_session(admin_url: &str) -> Result<PgConnection> {
    // The error never echoes the URL: it carries the password.
    let opts: PgConnectOptions = admin_url
        .parse()
        .map_err(|_| anyhow!("parsing the admin database URL"))?;
    let mut conn = PgConnection::connect_with(&opts)
        .await
        .context("connecting the scratch owner session")?;
    for set in [
        "SET statement_timeout = 0",
        "SET lock_timeout = 0",
        "SET idle_session_timeout = 0",
        "SET idle_in_transaction_session_timeout = 0",
    ] {
        sqlx::raw_sql(set)
            .execute(&mut conn)
            .await
            .with_context(|| format!("running {set:?} on the scratch owner session"))?;
    }
    Ok(conn)
}

/// Whether `conn`'s session holds the owner lock `key`; `Err` once the session is gone (or the
/// query failed otherwise — [`connection_lost`] tells which).
pub(crate) async fn holds_owner_lock(conn: &mut PgConnection, key: i32) -> sqlx::Result<bool> {
    // A two-key advisory lock shows as `classid` = first key, `objid` = second, `objsubid` = 2.
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE locktype = 'advisory' AND granted \
         AND pid = pg_backend_pid() AND objsubid = 2 \
         AND classid = ($1::int4)::oid AND objid = ($2::int4)::oid)",
    )
    .bind(OWNER_LOCK_CLASS)
    .bind(key)
    .fetch_one(conn)
    .await
}

/// Whether `e` means the session itself is gone (a dead socket, a terminated backend, a broken
/// protocol stream) rather than one statement failing.
pub(crate) fn connection_lost(e: &sqlx::Error) -> bool {
    match e {
        sqlx::Error::Io(_)
        | sqlx::Error::Tls(_)
        | sqlx::Error::Protocol(_)
        | sqlx::Error::PoolClosed
        | sqlx::Error::WorkerCrashed => true,
        // Class 08 (connection exception) and 57P01–57P05 (the backend was shut down/terminated).
        sqlx::Error::Database(db) => db
            .code()
            .is_some_and(|c| c.starts_with("08") || c.starts_with("57P")),
        _ => false,
    }
}

/// The owner thread's loop: runs `on_owner_session`'s statements and pings the lock. `OWNER`
/// keeps the command sender for good, so this — and the lock — last until the process exits.
async fn serve(mut conn: PgConnection, key: i32, mut commands: mpsc::UnboundedReceiver<Command>) {
    let mut ping = tokio::time::interval(PING_EVERY);
    loop {
        tokio::select! {
            command = commands.recv() => {
                let Some((sql, reply)) = command else { return };
                let ran = sqlx::raw_sql(&sql)
                    .execute(&mut conn)
                    .await
                    .map(drop)
                    .with_context(|| format!("running {sql:?} on the scratch owner session"));
                let _ = reply.send(ran);
            }
            // A check that hangs (a half-open socket) is as lost as one that fails: no sweep
            // may meanwhile judge this run's databases by a lock it cannot prove held.
            _ = ping.tick() => match timeout(CHECK_TIMEOUT, holds_owner_lock(&mut conn, key)).await {
                Err(_) => lost("checking the lock timed out"),
                Ok(Ok(true)) => {}
                Ok(Ok(false)) => lost("the session no longer holds the lock"),
                Ok(Err(e)) if connection_lost(&e) => lost(&e.to_string()),
                // Some other failure of this one query: the lock is still held as long as the
                // session is; the next tick checks again.
                Ok(Err(e)) => match timeout(CHECK_TIMEOUT, conn.ping()).await {
                    Ok(Ok(())) => scratch::note(format!(
                        "warning: checking the scratch owner lock failed ({e}); retrying"
                    )),
                    Ok(Err(ping)) => lost(&format!("{e}; ping: {ping}")),
                    Err(_) => lost(&format!("{e}; ping timed out")),
                },
            },
        }
    }
}

/// The owner lock is gone while this process still owns live scratch databases: any other test
/// run's sweep would now drop them under the running tests. Re-locking could not undo a sweep
/// that already ran, so the run stops here, loudly.
fn lost(why: &str) -> ! {
    // `note`, not `eprintln!`: captured output is thrown away by the abort.
    scratch::note(format!(
        "FATAL: the scratch-database owner session lost its lock ({why}); aborting, or another \
         test run's sweep could drop this run's live databases"
    ));
    std::process::abort()
}
