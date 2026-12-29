//! m0018 — a script or command declares its access, `read` or `write` (issue #52).
//!
//! Every existing script and command becomes `write`: `read` is a conscious claim of its author,
//! reviewed in the approval like any other change. A version's content (the pack shape) carries
//! `access` only when it is `read` — absent is `write` — so no stored version is rewritten and
//! every approved hash stays put.

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0018_declared_access"
    }
}

const UP: &[&str] = &[
    "ALTER TABLE scripts
        ADD COLUMN access text NOT NULL DEFAULT 'write',
        ADD CONSTRAINT ck_scripts_access CHECK (access IN ('read', 'write'))",
    "ALTER TABLE commands
        ADD COLUMN access text NOT NULL DEFAULT 'write',
        ADD CONSTRAINT ck_commands_access CHECK (access IN ('read', 'write'))",
];

const DOWN: &[&str] = &[
    "ALTER TABLE commands DROP COLUMN access",
    "ALTER TABLE scripts DROP COLUMN access",
];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, UP).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, DOWN).await
    }
}
