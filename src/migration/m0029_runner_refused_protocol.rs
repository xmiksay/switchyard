//! m0029 — a runner's refused `hello` (#88): `/runner/connect` records the protocol version a
//! known runner's `hello` was refused for (`protocol_unsupported`) and when, and clears both on
//! its next accepted `hello`, so the Errors section can say why it is not connected instead of
//! only "offline". Strictly additive.

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0029_runner_refused_protocol"
    }
}

const UP: &[&str] = &[
    "ALTER TABLE runners ADD COLUMN refused_protocol integer, ADD COLUMN refused_at timestamptz",
    "ALTER TABLE runners ADD CONSTRAINT ck_runners_refused \
        CHECK ((refused_protocol IS NULL) = (refused_at IS NULL))",
];

const DOWN: &[&str] = &[
    "ALTER TABLE runners DROP CONSTRAINT ck_runners_refused",
    "ALTER TABLE runners DROP COLUMN refused_at, DROP COLUMN refused_protocol",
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
