//! m0023 — an index for a user's OAuth connections (issue #66): the expiry report reads every
//! `oauth_tokens` row of one user grouped by family (`store::oauth_connections`) on each nav
//! refresh, and the table had only its two hash indexes, so that was a sequential scan.
//! `(user_id, family_id, created_at)` serves the window over the user's families in index order.

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0023_oauth_tokens_user_family"
    }
}

const UP: &[&str] = &["CREATE INDEX ix_oauth_tokens_user_family \
     ON oauth_tokens (user_id, family_id, created_at)"];

const DOWN: &[&str] = &["DROP INDEX ix_oauth_tokens_user_family"];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, UP).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, DOWN).await
    }
}
