//! Scratch-database lifecycle shared by this crate's unit tests (`store::test_support`) and the
//! integration tests (`tests/it/common`, which includes this file by `#[path]`): naming, the
//! per-process owner lock, the startup sweep of dead runs' leftovers and the drop itself. The
//! including module provides `db` (`crate::db` / `switchyard::db`).
//!
//! A scratch name carries its process's owner key: `<prefix><owner:08x>_<uuid>`. Before it
//! creates any database, the process takes the session advisory lock `(OWNER_LOCK_CLASS, owner)`
//! on a connection of its own that lives as long as the process. Postgres releases that lock
//! when the connection dies with the process (a kill, an abort, a crash), so a lock that can be
//! taken proves its owner gone — and only then does [`sweep`] drop the owner's databases. A
//! concurrent `cargo test` on the same Postgres (`make test` runs the lib and the `it` binary,
//! another checkout) holds its own lock, so its databases are never touched.

use anyhow::{Context, Result, anyhow};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use tokio::sync::{OnceCell, mpsc, oneshot};
use uuid::Uuid;

use super::db;

/// The integration tests' scratch databases (`tests/it`).
pub(crate) const IT_PREFIX: &str = "switchyard_test_";
/// The crate's own unit tests' scratch databases (`store::test_support`).
pub(crate) const STORE_PREFIX: &str = "switchyard_store_test_";
/// Every prefix [`sweep`] looks at — and nothing else is ever dropped by it.
const PREFIXES: [&str; 2] = [IT_PREFIX, STORE_PREFIX];

/// First key of the two-key advisory lock a test process holds for its life; the second is its
/// owner key. Advisory locks are per database: every one of these is taken on `postgres`.
pub(crate) const OWNER_LOCK_CLASS: i32 = 0x5357_0001;

type Command = (String, oneshot::Sender<Result<()>>);

struct Owner {
    key: i32,
    session: mpsc::UnboundedSender<Command>,
}

static OWNER: OnceCell<Owner> = OnceCell::const_new();

/// This process's owner key. The first call registers it (the lock, on a connection kept by a
/// thread of its own, since every `#[tokio::test]` has a runtime that ends with the test) and
/// then sweeps what dead runs left behind.
pub(crate) async fn owner(admin_url: &str) -> Result<i32> {
    Ok(registered(admin_url).await?.key)
}

/// Runs `sql` on the owner's session, so whatever lock it takes is held for the process's life.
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
            match sweep(admin_url).await {
                Ok(dropped) if !dropped.is_empty() => eprintln!(
                    "dropped {} scratch database(s) left behind by dead test runs",
                    dropped.len()
                ),
                Ok(_) => {}
                Err(e) => eprintln!("warning: sweeping leftover scratch databases failed: {e:#}"),
            }
            Ok(owner)
        })
        .await
}

async fn register(admin_url: String) -> Result<Owner> {
    let key = i32::try_from(Uuid::new_v4().as_u128() & 0x7fff_ffff).context("owner key")?;
    let (ready_tx, ready_rx) = oneshot::channel::<Result<()>>();
    let (session, mut commands) = mpsc::unbounded_channel::<Command>();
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
                let conn = match lock_owner(&admin_url, key).await {
                    Ok(conn) => conn,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                let _ = ready_tx.send(Ok(()));
                // `OWNER` keeps the sender for good: this loop, and the lock, last until exit.
                while let Some((sql, reply)) = commands.recv().await {
                    let _ = reply.send(exec(&conn, &sql).await);
                }
            });
        })
        .context("spawning the scratch owner thread")?;
    ready_rx
        .await
        .context("the scratch owner thread died before registering")??;
    Ok(Owner { key, session })
}

async fn lock_owner(admin_url: &str, key: i32) -> Result<DatabaseConnection> {
    let conn = db::connect_session(admin_url)
        .await
        .context("connecting the scratch owner session")?;
    exec(
        &conn,
        &format!("SELECT pg_advisory_lock({OWNER_LOCK_CLASS}, {key})"),
    )
    .await?;
    Ok(conn)
}

/// A fresh scratch name owned by `owner` (at most 63 bytes, Postgres's identifier limit).
pub(crate) fn name(prefix: &str, owner: i32) -> String {
    format!("{prefix}{owner:08x}_{}", Uuid::new_v4().simple())
}

/// The owner key of a scratch name — `None` for anything that is not exactly
/// `<prefix><8 hex>_<32 hex>` of a known prefix (a legacy name, someone else's database).
fn owner_of(name: &str) -> Option<i32> {
    let rest = PREFIXES.iter().find_map(|p| name.strip_prefix(p))?;
    let (owner, id) = rest.split_once('_')?;
    let hex = |s: &str, len: usize| {
        s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    };
    if !hex(owner, 8) || !hex(id, 32) {
        return None;
    }
    i32::try_from(u32::from_str_radix(owner, 16).ok()?).ok()
}

/// A `LIKE` pattern matching names that start with `prefix`, `_` taken literally.
pub(crate) fn like_prefix(prefix: &str) -> String {
    format!("{}%", prefix.replace('_', "\\_"))
}

/// Drops every scratch database whose owner is provably dead (its owner lock can be taken) and
/// returns their names. A live owner's databases, legacy names and anything outside
/// [`PREFIXES`] stay.
pub(crate) async fn sweep(admin_url: &str) -> Result<Vec<String>> {
    let admin = db::connect_session(admin_url)
        .await
        .context("connecting the sweep session")?;
    let swept = sweep_on(&admin).await;
    admin.close().await.context("closing the sweep session")?;
    swept
}

async fn sweep_on(admin: &DatabaseConnection) -> Result<Vec<String>> {
    let names = databases_like(admin, &PREFIXES.map(like_prefix)).await?;
    let mut dropped = Vec::new();
    for name in names {
        let Some(owner) = owner_of(&name) else {
            continue;
        };
        if !try_lock(admin, OWNER_LOCK_CLASS, owner).await? {
            continue;
        }
        // The owner is dead, so nothing of its run can still be connected: `FORCE` only clears
        // a backend Postgres has not reaped yet.
        let result = drop_database(admin, &name).await;
        unlock(admin, OWNER_LOCK_CLASS, owner).await?;
        match result {
            Ok(()) => dropped.push(name),
            Err(e) => eprintln!("warning: could not drop leftover {name}: {e:#}"),
        }
    }
    Ok(dropped)
}

/// The names in `pg_database` matching any of the `LIKE` patterns, sorted.
pub(crate) async fn databases_like(
    admin: &DatabaseConnection,
    patterns: &[String],
) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for pattern in patterns {
        let rows = admin
            .query_all(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT datname FROM pg_database WHERE datname LIKE $1",
                [pattern.as_str().into()],
            ))
            .await
            .context("listing databases")?;
        for row in rows {
            names.push(row.try_get::<String>("", "datname")?);
        }
    }
    names.sort();
    Ok(names)
}

/// `pg_try_advisory_lock(class, key)` on `conn`, which must be a single session.
pub(crate) async fn try_lock(conn: &DatabaseConnection, class: i32, key: i32) -> Result<bool> {
    let row = conn
        .query_one(Statement::from_string(
            DatabaseBackend::Postgres,
            format!("SELECT pg_try_advisory_lock({class}, {key}) AS got"),
        ))
        .await
        .context("trying an advisory lock")?
        .context("pg_try_advisory_lock returned no row")?;
    row.try_get::<bool>("", "got")
        .context("reading pg_try_advisory_lock")
}

pub(crate) async fn unlock(conn: &DatabaseConnection, class: i32, key: i32) -> Result<()> {
    exec(conn, &format!("SELECT pg_advisory_unlock({class}, {key})")).await
}

pub(crate) async fn exec(conn: &DatabaseConnection, sql: &str) -> Result<()> {
    conn.execute(Statement::from_string(DatabaseBackend::Postgres, sql))
        .await
        .with_context(|| format!("running {sql:?}"))?;
    Ok(())
}

/// `DROP DATABASE … WITH (FORCE)`, retried: `FORCE` intermittently trips "permission denied to
/// terminate process" on a backend not owned by our role (an autovacuum worker, say).
async fn drop_database(admin: &DatabaseConnection, name: &str) -> Result<()> {
    let stmt = format!(r#"DROP DATABASE IF EXISTS "{name}" WITH (FORCE)"#);
    let mut last = None;
    for attempt in 0..3 {
        match exec(admin, &stmt).await {
            Ok(()) => return Ok(()),
            Err(e) => last = Some(e),
        }
        tokio::time::sleep(std::time::Duration::from_millis(50 * (attempt + 1))).await;
    }
    Err(last.unwrap_or_else(|| anyhow!("dropping {name}")))
}

/// Drops one scratch database at the end of its test. A failure is a warning, not a test failure:
/// the test's assertions have already run, and the next run's [`sweep`] retries it.
pub(crate) async fn drop_scratch(admin_url: &str, name: &str) {
    let dropped = async {
        let admin = db::connect(admin_url)
            .await
            .context("connecting to the admin (postgres) database")?;
        let dropped = drop_database(&admin, name).await;
        admin
            .close()
            .await
            .context("closing the admin connection")?;
        dropped
    }
    .await;
    if let Err(e) = dropped {
        eprintln!(
            "warning: could not drop scratch database {name} ({e:#}); the next run sweeps it"
        );
    }
}

/// [`drop_scratch`] from a `Drop` impl — also while a panicking test unwinds — on a thread with
/// its own runtime: the test's runtime may be single-threaded and is blocked right here.
pub(crate) fn drop_blocking(admin_url: String, name: String) {
    let joined = std::thread::Builder::new()
        .name("scratch-db-drop".into())
        .spawn(move || {
            match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt.block_on(drop_scratch(&admin_url, &name)),
                Err(e) => eprintln!("warning: no runtime to drop scratch database {name}: {e}"),
            }
        })
        .map(std::thread::JoinHandle::join);
    if !matches!(joined, Ok(Ok(()))) {
        eprintln!("warning: the scratch database drop thread failed; the next run sweeps it");
    }
}

#[cfg(test)]
mod tests {
    use super::{IT_PREFIX, STORE_PREFIX, like_prefix, name, owner_of};

    #[test]
    fn names_round_trip_their_owner_and_fit_an_identifier() {
        for prefix in [IT_PREFIX, STORE_PREFIX] {
            let n = name(prefix, 0x7fff_ffff);
            assert!(n.len() <= 63, "{n} is longer than a Postgres identifier");
            assert_eq!(owner_of(&n), Some(0x7fff_ffff));
            assert_eq!(owner_of(&name(prefix, 0)), Some(0));
        }
    }

    #[test]
    fn only_exact_scratch_names_have_an_owner() {
        let id = "0123456789abcdef0123456789abcdef";
        for other in [
            format!("switchyard_test_{id}"), // legacy: no owner, never swept
            format!("switchyard_test_0000000g_{id}"), // not hex
            format!("switchyard_test_00000001_{id}x"),
            format!("switchyard_test_0000001_{id}"),
            format!("switchyard_test_00000001_{}", id.to_uppercase()),
            format!("switchyard_tpl_00000001_{id}"),
            format!("api2mcp_test_00000001_{id}"),
            format!("xswitchyard_test_00000001_{id}"),
            "switchyard".to_owned(),
            "switchyard_test_".to_owned(),
        ] {
            assert_eq!(owner_of(&other), None, "{other}");
        }
        assert_eq!(
            owner_of(&format!("switchyard_test_0000002a_{id}")),
            Some(42)
        );
        assert_eq!(
            owner_of(&format!("switchyard_store_test_80000000_{id}")),
            None
        );
    }

    #[test]
    fn like_prefix_escapes_underscores() {
        assert_eq!(like_prefix("switchyard_test_"), "switchyard\\_test\\_%");
    }
}
