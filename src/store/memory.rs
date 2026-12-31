//! An agent's memory (issue #65): its files, read as a view sees them — the live files, or a
//! draft layer over them — and written by one locked transaction per file change
//! (`memory_write`). The change log is `memory_changes`. A read of a draft layer runs inside the
//! layer's liveness check (`state_layers::draft_alive`), like script state's.

use sea_orm::{ConnectionTrait, DatabaseConnection, QueryResult, Statement, TransactionTrait};

use uuid::Uuid;

use crate::model::{MemoryFile, MemoryUsage, MemoryView, Slug};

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

    /// Whether draft layer `layer` holds any file of `agent` — the runtime used it as that
    /// agent's layer (a draft run reaching the agent wrote there).
    pub async fn holds_layer(&self, agent: &Slug, layer: Uuid) -> Result<bool, StoreError> {
        let ctx = "memory::holds_layer";
        let row = self
            .db
            .query_one(stmt(
                "SELECT EXISTS (SELECT 1 FROM agent_memory_files \
                 WHERE agent_slug = $1 AND layer = $2) AS held",
                vec![agent.as_str().into(), layer.into()],
            ))
            .await
            .map_err(db_err(ctx))?;
        match row {
            Some(r) => r.try_get("", "held").map_err(db_err(ctx)),
            None => Ok(false),
        }
    }
}

/// The files and bytes of `files` without tombstones, `except` one file.
pub fn usage_of(files: &[MemoryFile], except: Option<&str>) -> MemoryUsage {
    files
        .iter()
        .filter(|f| !f.deleted() && Some(f.file.as_str()) != except)
        .fold(MemoryUsage::default(), |u, f| MemoryUsage {
            files: u.files + 1,
            bytes: u.bytes + f.bytes,
        })
}
