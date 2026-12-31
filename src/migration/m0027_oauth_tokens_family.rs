//! m0027 — an index on `oauth_tokens.family_id` (#76): every rotation reads its family's first
//! issuance under the family lock (the absolute lifetime), a revocation updates the family's rows,
//! and the retention sweep groups the table by family — the table had only its hash indexes and
//! m0023's `(user_id, family_id, created_at)`, which a lookup by family alone cannot use.
//! `(family_id, created_at)` also hands the family's `min(created_at)` straight from the index.

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0027_oauth_tokens_family"
    }
}

const UP: &[&str] =
    &["CREATE INDEX ix_oauth_tokens_family ON oauth_tokens (family_id, created_at)"];

const DOWN: &[&str] = &["DROP INDEX ix_oauth_tokens_family"];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, UP).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, DOWN).await
    }
}
