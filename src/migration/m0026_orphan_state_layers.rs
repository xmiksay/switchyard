//! m0026 — a draft's state layer dies with its version's decision and with its author (#85);
//! before that fix, decided drafts and drafts of deleted users left their layers' rows behind.
//! This deletes them once: every layer whose version is no longer pending or has no author.
//! A data cleanup with nothing to restore — `down` is a no-op.

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0026_orphan_state_layers"
    }
}

const UP: &[&str] = &["DELETE FROM state_entries WHERE layer IN \
     (SELECT id FROM versions WHERE status <> 'pending' OR author_id IS NULL)"];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, UP).await
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Ok(())
    }
}
