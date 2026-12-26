//! The few counts `/metrics` reports (`server::health`), each one query over a partial index
//! (`ix_runs_active`, `ix_hook_deliveries_due`).

use std::collections::BTreeMap;

use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

use super::{DeliveryStore, RunStore, StoreError, db_err};

impl RunStore {
    /// Runs per active status (`queued`, `dispatched`, `running`); a status with none is absent.
    pub async fn active_counts(&self) -> Result<BTreeMap<String, i64>, StoreError> {
        let rows = self
            .db
            .query_all(Statement::from_string(
                DatabaseBackend::Postgres,
                "SELECT status, count(*) AS n FROM runs \
                 WHERE status IN ('queued', 'dispatched', 'running') GROUP BY status",
            ))
            .await
            .map_err(db_err("run::active_counts"))?;
        rows.iter()
            .map(|r| {
                Ok((
                    r.try_get::<String>("", "status")
                        .map_err(db_err("run::active_counts"))?,
                    r.try_get::<i64>("", "n")
                        .map_err(db_err("run::active_counts"))?,
                ))
            })
            .collect()
    }
}

impl DeliveryStore {
    /// Deliveries of every hook still waiting for a run.
    pub async fn pending_total(&self) -> Result<i64, StoreError> {
        let row = self
            .db
            .query_one(Statement::from_string(
                DatabaseBackend::Postgres,
                "SELECT count(*) AS n FROM hook_deliveries WHERE status = 'pending'",
            ))
            .await
            .map_err(db_err("delivery::pending_total"))?;
        Ok(row
            .map(|r| r.try_get::<i64>("", "n"))
            .transpose()
            .map_err(db_err("delivery::pending_total"))?
            .unwrap_or(0))
    }
}
