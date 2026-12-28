//! The registry of sealed columns and the key-rotation sweep behind `switchyard secrets status|
//! rotate` (identity §8).
//!
//! [`SEALED_COLUMNS`] lists every JSONB column holding a [`Sealed`] value. The baseline marks each
//! one `COMMENT ON COLUMN … IS 'sealed'`, and an integration test compares the two, so a new
//! sealed column that is not registered here fails the build instead of silently missing every
//! rotation.
//!
//! **Rotation is optimistic and never destructive.** Rows not under the active key are read in
//! id order, rewrapped ([`SecretBackend::rewrap`]) and written back with `WHERE col = <old>`; a
//! row the server changed in the meantime (a grant refresh rotated its token) is skipped, since
//! the server already sealed it with the active key. A value that does not open (an unknown kid,
//! a tampered row) is counted and left exactly as it is.

use std::collections::BTreeMap;
use std::sync::Arc;

use sea_orm::{ConnectionTrait, DatabaseConnection, Statement, Value as DbValue};
use uuid::Uuid;

use crate::secret::{Aad, Sealed, SecretBackend};

use super::{StoreError, db_err};

/// One sealed JSONB column; its row id column is always `id` (uuid), which is also the AAD's row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SealedColumn {
    pub table: &'static str,
    pub column: &'static str,
}

/// Every sealed column in the schema.
pub const SEALED_COLUMNS: &[SealedColumn] = &[
    SealedColumn {
        table: "authorizations",
        column: "credential",
    },
    SealedColumn {
        table: "external_apps",
        column: "client_secret",
    },
    SealedColumn {
        table: "grants",
        column: "refresh_token",
    },
    SealedColumn {
        table: "hooks",
        column: "secret",
    },
    SealedColumn {
        table: "scope_vars",
        column: "value",
    },
    SealedColumn {
        table: "versions",
        column: "sealed",
    },
];

/// What one `rotate` pass did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RotateReport {
    /// Rewrapped onto the active key (or, on a dry run, would have been).
    pub rewrapped: u64,
    /// Changed by someone else between the read and the write; left to them.
    pub skipped: u64,
    /// Does not open with any configured key; left untouched.
    pub unreadable: u64,
}

#[derive(Clone)]
pub struct SealedStore {
    db: DatabaseConnection,
    secrets: Arc<dyn SecretBackend>,
}

impl SealedStore {
    pub fn new(db: DatabaseConnection, secrets: Arc<dyn SecretBackend>) -> Self {
        Self { db, secrets }
    }

    /// Value counts per `table.column` and key id.
    pub async fn status(&self) -> Result<BTreeMap<(String, String), u64>, StoreError> {
        let mut out = BTreeMap::new();
        for col in SEALED_COLUMNS {
            let sql = format!(
                "SELECT {c}->>'kid' AS kid, count(*) AS n FROM {t} WHERE {c} IS NOT NULL GROUP BY 1",
                t = col.table,
                c = col.column
            );
            let rows = self
                .db
                .query_all(Statement::from_string(self.db.get_database_backend(), sql))
                .await
                .map_err(db_err("sealed::status"))?;
            for row in rows {
                let kid: Option<String> =
                    row.try_get("", "kid").map_err(db_err("sealed::status"))?;
                let n: i64 = row.try_get("", "n").map_err(db_err("sealed::status"))?;
                out.insert(
                    (
                        format!("{}.{}", col.table, col.column),
                        kid.unwrap_or_default(),
                    ),
                    n.max(0) as u64,
                );
            }
        }
        Ok(out)
    }

    /// Rewraps every value not under the active key, `batch` rows at a time. Idempotent; safe
    /// while the server runs.
    pub async fn rotate(&self, dry_run: bool, batch: u64) -> Result<RotateReport, StoreError> {
        let mut report = RotateReport::default();
        let active = self.secrets.active_kid();
        for col in SEALED_COLUMNS {
            let mut after = Uuid::nil();
            loop {
                let rows = self.stale_rows(col, &active, after, batch.max(1)).await?;
                let Some((last, _)) = rows.last() else {
                    break;
                };
                after = *last;
                for (id, raw) in rows {
                    self.rotate_one(col, id, raw, dry_run, &mut report).await?;
                }
            }
        }
        Ok(report)
    }

    async fn stale_rows(
        &self,
        col: &SealedColumn,
        active: &str,
        after: Uuid,
        limit: u64,
    ) -> Result<Vec<(Uuid, serde_json::Value)>, StoreError> {
        let sql = format!(
            "SELECT id, {c} AS v FROM {t} WHERE {c} IS NOT NULL \
             AND ({c}->>'kid' IS DISTINCT FROM $1) AND id > $2 ORDER BY id LIMIT $3",
            t = col.table,
            c = col.column
        );
        let rows = self
            .db
            .query_all(Statement::from_sql_and_values(
                self.db.get_database_backend(),
                sql,
                [
                    DbValue::from(active.to_owned()),
                    DbValue::from(after),
                    DbValue::from(limit as i64),
                ],
            ))
            .await
            .map_err(db_err("sealed::stale_rows"))?;
        rows.into_iter()
            .map(|row| {
                let id: Uuid = row
                    .try_get("", "id")
                    .map_err(db_err("sealed::stale_rows"))?;
                let v: serde_json::Value =
                    row.try_get("", "v").map_err(db_err("sealed::stale_rows"))?;
                Ok((id, v))
            })
            .collect()
    }

    async fn rotate_one(
        &self,
        col: &SealedColumn,
        id: Uuid,
        raw: serde_json::Value,
        dry_run: bool,
        report: &mut RotateReport,
    ) -> Result<(), StoreError> {
        let aad = Aad {
            table: col.table,
            column: col.column,
            row_id: id,
        };
        let rewrapped = match serde_json::from_value::<Sealed>(raw.clone()) {
            Ok(sealed) => self.secrets.rewrap(&aad, &sealed).await.ok(),
            Err(_) => None,
        };
        let Some(rewrapped) = rewrapped else {
            tracing::warn!(table = col.table, column = col.column, %id, "secrets rotate: value does not open, left untouched");
            report.unreadable += 1;
            return Ok(());
        };
        if dry_run {
            report.rewrapped += 1;
            return Ok(());
        }
        let new = serde_json::to_value(rewrapped)
            .map_err(|e| StoreError::Internal(format!("encoding a sealed value: {e}")))?;
        let sql = format!(
            "UPDATE {t} SET {c} = $1 WHERE id = $2 AND {c} = $3",
            t = col.table,
            c = col.column
        );
        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                self.db.get_database_backend(),
                sql,
                [DbValue::from(new), DbValue::from(id), DbValue::from(raw)],
            ))
            .await
            .map_err(db_err("sealed::rotate_one"))?;
        if res.rows_affected() == 1 {
            report.rewrapped += 1;
        } else {
            report.skipped += 1;
        }
        Ok(())
    }

    /// `(table, column)` of every column the schema comments as `'sealed'` — what the registry
    /// test compares [`SEALED_COLUMNS`] against.
    pub async fn commented_columns(&self) -> Result<Vec<(String, String)>, StoreError> {
        let sql = "SELECT c.relname AS t, a.attname AS c FROM pg_description d \
                   JOIN pg_class c ON c.oid = d.objoid \
                   JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = d.objsubid \
                   JOIN pg_namespace n ON n.oid = c.relnamespace \
                   WHERE d.description = 'sealed' AND n.nspname = current_schema() \
                   ORDER BY 1, 2";
        let rows = self
            .db
            .query_all(Statement::from_string(
                self.db.get_database_backend(),
                sql.to_owned(),
            ))
            .await
            .map_err(db_err("sealed::commented_columns"))?;
        rows.into_iter()
            .map(|row| {
                Ok((
                    row.try_get("", "t")
                        .map_err(db_err("sealed::commented_columns"))?,
                    row.try_get("", "c")
                        .map_err(db_err("sealed::commented_columns"))?,
                ))
            })
            .collect()
    }
}
