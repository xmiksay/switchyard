//! m0014 — a remembered OAuth consent names its RFC 8707 resource (roadmap Fáze 11 review).
//!
//! **`oauth_consents.resource`**: the resource the user approved (`NULL`: none, i.e. all of
//! `/mcp`). The consent screen's fast path matches it exactly, so a client approved for one
//! endpoint cannot come back for every endpoint (and the control plane) without asking again.

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0014_oauth_consent_resource"
    }
}

const UP: &[&str] = &["ALTER TABLE oauth_consents ADD COLUMN resource text NULL"];

const DOWN: &[&str] = &["ALTER TABLE oauth_consents DROP COLUMN resource"];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, UP).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, DOWN).await
    }
}
