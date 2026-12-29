//! Scratch-database lifecycle shared by this crate's unit tests (`store::test_support`) and the
//! integration tests (`tests/it/common`, which includes this file and `scratch_owner` by
//! `#[path]`): naming, creating one ([`create`]), the startup sweep of dead runs' leftovers, the
//! drop itself and the [`Guard`] that owns one database. The including module provides `db`
//! (`crate::db` / `switchyard::db`), `scratch_owner` and `with_db_name(url, database)`.
//!
//! A scratch name carries its process's owner key: `<prefix><owner:08x>_<uuid>`. The process
//! holds the session advisory lock `(OWNER_LOCK_CLASS, owner)` for its whole life
//! (`scratch_owner`); Postgres releases it when the process dies (a kill, an abort, a crash), so
//! a lock that can be taken proves its owner gone — and only then, and only when no client is
//! still connected to it, does [`sweep`] drop the owner's databases. A concurrent `cargo test` on
//! the same Postgres (`make test` runs the lib and the `it` binary, another checkout) holds its
//! own lock, so its databases are not touched — unless its owner session is lost, and then that
//! run aborts itself within a ping (`scratch_owner`).

use std::io::Write as _;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, QueryResult, Statement, Value,
};
use uuid::Uuid;

use super::{db, scratch_owner, with_db_name};

/// The integration tests' scratch databases (`tests/it`).
pub(crate) const IT_PREFIX: &str = "switchyard_test_";
/// The crate's own unit tests' scratch databases (`store::test_support`).
pub(crate) const STORE_PREFIX: &str = "switchyard_store_test_";
/// Every prefix [`sweep`] looks at — and nothing else is ever dropped by it.
const PREFIXES: [&str; 2] = [IT_PREFIX, STORE_PREFIX];

/// First key of the two-key advisory lock a test process holds for its life; the second is its
/// owner key. Advisory locks are per database: every one of these is taken on `postgres`.
pub(crate) const OWNER_LOCK_CLASS: i32 = 0x5357_0001;

/// How long a dropping guard waits for its connection pool to close before it drops anyway. A
/// guard dropped without `release` (a test that skipped `ScratchDb::teardown()`, or panicked)
/// usually waits all of it: the pool's sockets belong to the test's runtime, blocked in `Drop`.
const CLOSE_WAIT: Duration = Duration::from_millis(200);

/// A random 31-bit owner key (non-negative, so its `{:08x}` is the name's owner part).
pub(crate) fn random_key() -> i32 {
    // Masked to 31 bits: the cast is lossless.
    (Uuid::new_v4().as_u128() & 0x7fff_ffff) as i32
}

/// Whether `s` is exactly `len` lowercase hex digits: the shape of every generated part of a test
/// database name (an owner key, a uuid, a template's fingerprint). Uppercase never matches — the
/// harness only ever writes lowercase, so anything else is not its name.
pub(crate) fn is_lower_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A harness note or warning, straight to stderr: `eprintln!` lands in the output capture of the
/// test that runs it (or spawned its thread), which a passing test throws away.
pub(crate) fn note(msg: impl std::fmt::Display) {
    let _ = writeln!(std::io::stderr(), "{msg}");
}

/// A fresh scratch name owned by `owner` (at most 63 bytes, Postgres's identifier limit).
pub(crate) fn name(prefix: &str, owner: i32) -> String {
    format!("{prefix}{owner:08x}_{}", Uuid::new_v4().simple())
}

/// The owner key of a scratch name — `None` for anything that is not exactly
/// `<prefix><8 hex>_<32 hex>` of a known prefix (a legacy name, someone else's database).
pub(super) fn owner_of(name: &str) -> Option<i32> {
    let rest = PREFIXES.iter().find_map(|p| name.strip_prefix(p))?;
    let (owner, id) = rest.split_once('_')?;
    if !is_lower_hex(owner, 8) || !is_lower_hex(id, 32) {
        return None;
    }
    i32::try_from(u32::from_str_radix(owner, 16).ok()?).ok()
}

/// A freshly created scratch database: its connection, its URL and the guard that drops it.
pub(crate) struct Created {
    pub(crate) conn: DatabaseConnection,
    pub(crate) url: String,
    pub(crate) guard: Guard,
}

/// Creates `<prefix><owner>_<uuid>` on `base_url`'s server — a copy of `template` when given —
/// under this process's owner key (registered by the first call) and connects to it. The guard
/// owns it from right after its `CREATE DATABASE`, so any later failure drops it again.
pub(crate) async fn create(
    base_url: &str,
    prefix: &str,
    template: Option<&str>,
) -> Result<Created> {
    let admin_url = with_db_name(base_url, "postgres")?;
    let owner = scratch_owner::owner(&admin_url).await?;
    let name = name(prefix, owner);
    let from = template
        .map(|t| format!(r#" TEMPLATE "{t}""#))
        .unwrap_or_default();

    let admin = db::connect(&admin_url)
        .await
        .context("connecting to the admin (postgres) database")?;
    exec(&admin, &format!(r#"CREATE DATABASE "{name}"{from}"#))
        .await
        .with_context(|| format!("creating scratch database {name}"))?;
    // From here on, any `?` drops the database again.
    let mut guard = Guard::new(admin_url, name.clone());
    admin
        .close()
        .await
        .context("closing the admin connection")?;

    let url = with_db_name(base_url, &name)?;
    let conn = db::connect(&url)
        .await
        .with_context(|| format!("connecting to scratch database {name}"))?;
    guard.attach(&conn);
    Ok(Created { conn, url, guard })
}

/// A `LIKE` pattern matching names that start with `prefix`, `_` taken literally.
pub(crate) fn like_prefix(prefix: &str) -> String {
    format!("{}%", prefix.replace('_', "\\_"))
}

/// Drops every scratch database whose owner is provably dead (its owner lock can be taken and no
/// client is connected to it) and returns their names. A live owner's databases, legacy names
/// and anything outside [`PREFIXES`] stay.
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
        match try_lock(admin, OWNER_LOCK_CLASS, owner).await {
            Ok(true) => {}
            Ok(false) => continue,
            Err(e) => {
                note(format!("warning: could not judge leftover {name}: {e:#}"));
                continue;
            }
        }
        // A free lock is the first proof; no client connected is the second — a run whose owner
        // session was lost somehow while its tests go on still has connections. No `FORCE`: a
        // client connecting meanwhile makes the drop fail, never gets cut off.
        let result = match client_backends(admin, &name).await {
            Ok(0) => drop_database(admin, &name, false).await.map(|()| true),
            Ok(_) => Ok(false),
            Err(e) => Err(e),
        };
        if let Err(e) = unlock(admin, OWNER_LOCK_CLASS, owner).await {
            note(format!(
                "warning: could not release the owner lock of {name}: {e:#}"
            ));
        }
        match result {
            Ok(true) => dropped.push(name),
            Ok(false) => note(format!(
                "note: kept leftover {name}: a client is still connected"
            )),
            Err(e) => note(format!("warning: could not drop leftover {name}: {e:#}")),
        }
    }
    Ok(dropped)
}

/// The names in `pg_database` matching any of the `LIKE` patterns, sorted.
pub(crate) async fn databases_like(
    admin: &DatabaseConnection,
    patterns: &[String],
) -> Result<Vec<String>> {
    if patterns.is_empty() {
        return Ok(Vec::new());
    }
    let params: Vec<String> = (1..=patterns.len()).map(|i| format!("${i}")).collect();
    let values: Vec<Value> = patterns.iter().map(|p| p.as_str().into()).collect();
    let rows = admin
        .query_all(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            format!(
                "SELECT datname FROM pg_database WHERE datname LIKE ANY(ARRAY[{}]) \
                 ORDER BY datname",
                params.join(", ")
            ),
            values,
        ))
        .await
        .context("listing databases")?;
    datnames(&rows)
}

/// The `datname` column of `rows`.
pub(crate) fn datnames(rows: &[QueryResult]) -> Result<Vec<String>> {
    rows.iter()
        .map(|row| row.try_get::<String>("", "datname").map_err(Into::into))
        .collect()
}

/// Sessions connected to `name` other than autovacuum workers (a plain `DROP DATABASE` ends
/// those itself). Fail-safe: a row of any other or unknown (`NULL`) type counts as a client —
/// and a role with only `CREATEDB` (no `pg_read_all_stats`) sees `NULL` as the `backend_type` of
/// every session not its own, autovacuum workers included, so for it an autovacuum worker keeps
/// the database too, until the next sweep.
async fn client_backends(admin: &DatabaseConnection, name: &str) -> Result<i64> {
    let row = admin
        .query_one(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT count(*) AS n FROM pg_stat_activity \
             WHERE datname = $1 AND backend_type IS DISTINCT FROM 'autovacuum worker'",
            [name.into()],
        ))
        .await
        .context("reading pg_stat_activity")?
        .context("count returned no row")?;
    row.try_get::<i64>("", "n")
        .context("reading pg_stat_activity")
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

/// `DROP DATABASE`, retried. `force` only for a database of our own: `FORCE` intermittently
/// trips "permission denied to terminate process" on a backend not owned by our role (an
/// autovacuum worker, say), and without it a lingering connection fails the attempt.
pub(crate) async fn drop_database(
    admin: &DatabaseConnection,
    name: &str,
    force: bool,
) -> Result<()> {
    const ATTEMPTS: u64 = 3;
    let with = if force { " WITH (FORCE)" } else { "" };
    let stmt = format!(r#"DROP DATABASE IF EXISTS "{name}"{with}"#);
    let mut last = None;
    for attempt in 1..=ATTEMPTS {
        match exec(admin, &stmt).await {
            Ok(()) => return Ok(()),
            Err(e) => last = Some(e),
        }
        if attempt < ATTEMPTS {
            tokio::time::sleep(Duration::from_millis(50 * attempt)).await;
        }
    }
    Err(last.unwrap_or_else(|| anyhow!("dropping {name}")))
}

/// Drops one of this process's scratch databases (`FORCE`: whatever is still connected is ours).
/// A failure is a warning, not a test failure: the test's assertions have already run, and the
/// next run's [`sweep`] retries it.
async fn drop_scratch(admin_url: &str, name: &str) {
    let dropped = async {
        let admin = db::connect(admin_url)
            .await
            .context("connecting to the admin (postgres) database")?;
        let dropped = drop_database(&admin, name, true).await;
        admin
            .close()
            .await
            .context("closing the admin connection")?;
        dropped
    }
    .await;
    if let Err(e) = dropped {
        note(format!(
            "warning: could not drop scratch database {name} ({e:#}); the next run sweeps it"
        ));
    }
}

/// Owns one scratch database from right after its `CREATE DATABASE`: whatever fails after that
/// (connecting, migrating, an assertion, a panic) still drops it. [`Guard::release`] is the
/// preferred end — it closes the connection and drops the database on the test's own runtime;
/// `Drop` does the same on a thread of its own and blocks the test's runtime meanwhile.
pub(crate) struct Guard {
    admin_url: String,
    /// `None` once released.
    name: Option<String>,
    /// A clone of the test's connection (one shared pool), closed before the drop.
    conn: Option<DatabaseConnection>,
}

impl Guard {
    pub(crate) fn new(admin_url: String, name: String) -> Self {
        Self {
            admin_url,
            name: Some(name),
            conn: None,
        }
    }

    /// Takes a clone of the connection to the database, to close it before the drop.
    pub(crate) fn attach(&mut self, conn: &DatabaseConnection) {
        self.conn = Some(conn.clone());
    }

    /// The database's name. `release` and `Drop` consume the guard, so a caller always sees it.
    pub(crate) fn name(&self) -> &str {
        self.name.as_deref().unwrap_or_default()
    }

    /// Closes the connection and drops the database. A failed drop is a warning; a failed close
    /// is an error, and the guard's `Drop` still drops the database.
    pub(crate) async fn release(mut self) -> Result<()> {
        if let Some(conn) = self.conn.take() {
            conn.close()
                .await
                .context("closing the scratch connection")?;
        }
        if let Some(name) = self.name.take() {
            drop_scratch(&self.admin_url, &name).await;
        }
        Ok(())
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        if let Some(name) = self.name.take() {
            drop_blocking(self.admin_url.clone(), name, self.conn.take());
        }
    }
}

/// [`drop_scratch`] from a `Drop` impl — also while a panicking test unwinds — on a thread with
/// its own runtime: the test's runtime may be single-threaded and is blocked right here. The
/// pool is closed first if that finishes within [`CLOSE_WAIT`] (its sockets belong to the
/// blocked runtime, so it may not); `FORCE` ends whatever stays connected.
fn drop_blocking(admin_url: String, name: String, conn: Option<DatabaseConnection>) {
    let joined = std::thread::Builder::new()
        .name("scratch-db-drop".into())
        .spawn(move || {
            match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt.block_on(async move {
                    if let Some(conn) = conn {
                        // A task: a close that panics on a foreign runtime cannot skip the drop.
                        let closing = tokio::spawn(conn.close());
                        let _ = tokio::time::timeout(CLOSE_WAIT, closing).await;
                    }
                    drop_scratch(&admin_url, &name).await;
                }),
                Err(e) => note(format!(
                    "warning: no runtime to drop scratch database {name}: {e}"
                )),
            }
        })
        .map(std::thread::JoinHandle::join);
    if !matches!(joined, Ok(Ok(()))) {
        note("warning: the scratch database drop thread failed; the next run sweeps it");
    }
}
