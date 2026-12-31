//! Probes of a scratch database's state that tests about locks and draft layers share.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use uuid::Uuid;

/// Waits until `n` backends of this database wait for a lock.
pub async fn until_blocked(conn: &DatabaseConnection, n: i64) -> Result<()> {
    for _ in 0..500 {
        let row = conn
            .query_one(Statement::from_string(
                conn.get_database_backend(),
                "SELECT count(*) AS n FROM pg_locks l JOIN pg_stat_activity a ON a.pid = l.pid \
                 WHERE NOT l.granted AND a.datname = current_database()",
            ))
            .await?
            .context("a count row")?;
        if row.try_get::<i64>("", "n")? >= n {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    bail!("{n} blocked backends never showed up")
}

/// How many rows (entries and tombstones) draft layer `layer` holds.
pub async fn layer_rows(conn: &DatabaseConnection, layer: Uuid) -> Result<i64> {
    let row = conn
        .query_one(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT count(*) AS n FROM state_entries WHERE layer = $1",
            [layer.into()],
        ))
        .await?
        .context("a count")?;
    Ok(row.try_get("", "n")?)
}
