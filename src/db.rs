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
