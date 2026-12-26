//! Database connection and migration startup.

use anyhow::{Context, Result};
use sea_orm::sqlx::ConnectOptions as _;
use sea_orm::sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, SqlxPostgresConnector,
};
use sea_orm_migration::MigratorTrait;

use crate::migration::Migrator;

/// Arbitrary but stable key for the migration advisory lock. SeaORM's `Migrator::up` takes no
/// lock of its own, so two replicas starting together would otherwise race and can corrupt the
/// schema. Any process running migrations must use this exact key.
pub const MIGRATION_LOCK_KEY: i64 = 0x0A2C_0DE0_0001;

/// The leader lock: one `serve` per database (roadmap Fáze H). Hooks, schedules, runs and the
/// runner queue live partly in the process's memory, so a second instance would split them.
pub const LEADER_LOCK_KEY: i64 = 0x0A2C_0DE0_0002;

/// How long a waiting instance sleeps between attempts at the leader lock.
const LEADER_RETRY: std::time::Duration = std::time::Duration::from_secs(5);

/// The leader lock, held on its own session for the life of the process.
pub struct Leader {
    /// The session holding the lock ([`connect_session`]); migrations run on it too.
    pub conn: DatabaseConnection,
}

impl Leader {
    /// Waits until this process holds the leader lock: another instance holding it is logged
    /// and retried every few seconds. The server binds nothing before this returns.
    pub async fn acquire(database_url: &str) -> Result<Self> {
        loop {
            if let Some(leader) = Self::try_acquire(database_url).await? {
                return Ok(leader);
            }
            tracing::warn!("another switchyard instance holds the leader lock; waiting");
            tokio::time::sleep(LEADER_RETRY).await;
        }
    }

    /// The lock if it is free right now.
    pub async fn try_acquire(database_url: &str) -> Result<Option<Self>> {
        let conn = connect_session(database_url).await?;
        let row = conn
            .query_one(sea_orm::Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                format!("SELECT pg_try_advisory_lock({LEADER_LOCK_KEY}) AS got"),
            ))
            .await
            .context("trying the leader lock")?;
        let got = row
            .map(|r| r.try_get::<bool>("", "got"))
            .transpose()
            .context("reading the leader lock")?
            .unwrap_or(false);
        if got {
            Ok(Some(Self { conn }))
        } else {
            conn.close().await.context("closing a session")?;
            Ok(None)
        }
    }

    /// Whether this process still holds the lock. Asked of `pg_locks` for this very backend: a
    /// session that died was replaced by the pool with a fresh one that holds nothing. A failed
    /// query is an error, not a `false`: the caller decides whether one failure is a loss.
    pub async fn check(&self) -> Result<bool> {
        let sql = format!(
            "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE locktype = 'advisory' AND granted \
             AND pid = pg_backend_pid() AND classid = {} AND objid = {} AND objsubid = 1) AS held",
            LEADER_LOCK_KEY >> 32,
            LEADER_LOCK_KEY & 0xffff_ffff
        );
        let row = self
            .conn
            .query_one(sea_orm::Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                sql,
            ))
            .await
            .context("checking the leader lock")?;
        Ok(row
            .map(|r| r.try_get::<bool>("", "held"))
            .transpose()
            .context("reading the leader lock")?
            .unwrap_or(false))
    }

    /// [`Self::check`] with a failure read as "not held" (logged).
    pub async fn held(&self) -> bool {
        self.check().await.unwrap_or_else(|e| {
            tracing::error!(error = %e, "checking the leader lock failed");
            false
        })
    }
}

pub async fn connect(database_url: &str) -> Result<DatabaseConnection> {
    let mut opt = ConnectOptions::new(database_url.to_owned());
    opt.sqlx_logging_level(tracing::log::LevelFilter::Debug);
    Database::connect(opt).await.with_context(|| {
        format!(
            "connecting to {}",
            crate::config::redact_db_url(database_url)
        )
    })
}

/// One Postgres session that stays the same session: a pool of exactly one connection that is
/// never recycled for idleness or age. Session-scoped advisory locks belong to a backend, so a
/// lock and its unlock (or a lock meant to be held for the process's life) must go through a
/// connection like this — on an ordinary pool each statement may land on a different backend.
pub async fn connect_session(database_url: &str) -> Result<DatabaseConnection> {
    let redacted = || crate::config::redact_db_url(database_url);
    let opts: PgConnectOptions = database_url
        .parse()
        .with_context(|| format!("parsing {}", redacted()))?;
    let opts = opts.log_statements(tracing::log::LevelFilter::Debug);
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .min_connections(1)
        .idle_timeout(None)
        .max_lifetime(None)
        .connect_with(opts)
        .await
        .with_context(|| format!("connecting to {}", redacted()))?;
    Ok(SqlxPostgresConnector::from_sqlx_postgres_pool(pool))
}

/// Run all pending migrations under a session-scoped `pg_advisory_lock`, so two replicas
/// starting at once can't race `Migrator::up` and corrupt the schema. The lock key is a
/// hardcoded constant, never user input, so it is safe to interpolate directly rather than
/// bind as a query parameter.
///
/// `db` must be one session ([`connect_session`]): the lock and the unlock have to reach the
/// same backend, or the unlock misses and an idle pooled connection keeps the lock. It is
/// released on every path, including when migrating fails.
pub async fn run_migrations_locked(db: &DatabaseConnection) -> Result<()> {
    db.execute_unprepared(&format!("SELECT pg_advisory_lock({MIGRATION_LOCK_KEY})"))
        .await
        .context("acquiring migration advisory lock")?;

    let up_result = Migrator::up(db, None)
        .await
        .context("running database migrations");

    if let Err(e) = db
        .execute_unprepared(&format!("SELECT pg_advisory_unlock({MIGRATION_LOCK_KEY})"))
        .await
    {
        tracing::error!(error = %e, "failed to release migration advisory lock");
    }

    up_result
}
