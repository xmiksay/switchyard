//! An agent's memory (issue #65): its files, read as a view sees them — the live files, or a
//! draft layer over them — and written by one locked transaction per file change
//! (`memory_write`). The change log is `memory_changes`. A read of a draft layer runs inside the
//! layer's liveness check (`state_layers::draft_alive`), like script state's.

use sea_orm::{ConnectionTrait, DatabaseConnection, QueryResult, Statement, TransactionTrait};

use crate::model::{MemoryFile, MemoryUsage, MemoryView};

use super::memory_sql::{effective_all, effective_one, file_from_row, view_values};
use super::state_layers::draft_alive;
use super::stmt;
use super::{StoreError, db_err};

#[derive(Clone)]
pub struct MemoryStore {
    pub(super) db: DatabaseConnection,
}

impl MemoryStore {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// One read statement of `view`; in a draft layer after its liveness check, in one
    /// transaction, so a decision emptying the layer waits for it.
    pub(super) async fn read(
        &self,
        view: &MemoryView,
        query: Statement,
        ctx: &'static str,
    ) -> Result<Vec<QueryResult>, StoreError> {
        if view.layer.is_none() {
            return self.db.query_all(query).await.map_err(db_err(ctx));
        }
        let txn = self.db.begin().await.map_err(db_err(ctx))?;
        draft_alive(&txn, view.layer, ctx).await?;
        let rows = txn.query_all(query).await.map_err(db_err(ctx))?;
        txn.commit().await.map_err(db_err(ctx))?;
        Ok(rows)
    }

    /// Every file the view sees, by name; with `deleted`, tombstones too.
    pub async fn list(
        &self,
        view: &MemoryView,
        deleted: bool,
    ) -> Result<Vec<MemoryFile>, StoreError> {
        let ctx = "memory::list";
        let rows = self
            .read(view, stmt(&effective_all(), view_values(view)), ctx)
            .await?;
        let mut out = Vec::with_capacity(rows.len());
        for r in &rows {
            let (_, f) = file_from_row(r, ctx)?;
            if deleted || !f.deleted() {
                out.push(f);
            }
        }
        Ok(out)
    }

    /// The live files (no tombstones) a run starts with.
    pub async fn snapshot(&self, view: &MemoryView) -> Result<Vec<MemoryFile>, StoreError> {
        self.list(view, false).await
    }

    /// One file as the view sees it, a tombstone included.
    pub async fn get(
        &self,
        view: &MemoryView,
        file: &str,
    ) -> Result<Option<MemoryFile>, StoreError> {
        let ctx = "memory::get";
        let mut values = view_values(view);
        values.push(file.into());
        let rows = self.read(view, stmt(&effective_one(), values), ctx).await?;
        match rows.first() {
            Some(r) => Ok(Some(file_from_row(r, ctx)?.1)),
            None => Ok(None),
        }
    }

    /// How many files and bytes the view holds.
    pub async fn usage(&self, view: &MemoryView) -> Result<MemoryUsage, StoreError> {
        Ok(usage_of(&self.list(view, false).await?, None))
    }
}

/// The files and bytes of `files` without tombstones, `except` one file.
pub(super) fn usage_of(files: &[MemoryFile], except: Option<&str>) -> MemoryUsage {
    files
        .iter()
        .filter(|f| !f.deleted() && Some(f.file.as_str()) != except)
        .fold(MemoryUsage::default(), |u, f| MemoryUsage {
            files: u.files + 1,
            bytes: u.bytes + f.bytes,
        })
}
