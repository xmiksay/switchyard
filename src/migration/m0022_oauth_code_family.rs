//! m0022 — links an authorization code to the token family its redemption issued (issue #73):
//! `oauth_codes.family_id`, set in the same transaction that burns the code and inserts the
//! pair, so a second redemption of that code can revoke every token descended from it (RFC
//! 6749 §4.1.2). No foreign key: a family is a value shared by `oauth_tokens` rows, not a table.

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0022_oauth_code_family"
    }
}

const UP: &[&str] = &["ALTER TABLE oauth_codes ADD COLUMN family_id uuid NULL"];

const DOWN: &[&str] = &["ALTER TABLE oauth_codes DROP COLUMN family_id"];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, UP).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, DOWN).await
    }
}
