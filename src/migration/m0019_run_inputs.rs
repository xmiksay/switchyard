//! m0019 — what a command's or agent's run was given (issue #51): `runs.inputs`, written once when
//! its job is handed to a runner (`runtime::run_inputs`) — the rendered prompt or script, the
//! environment with every secret as `***`, the setup steps, the files and the reach — and each
//! setup step's end added as the runner reports it (protocol v4: its exit and the commit a
//! checkout left). Never a secret: every value a run is masked against is masked here too.

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0019_run_inputs"
    }
}

const UP: &[&str] = &["ALTER TABLE runs ADD COLUMN inputs jsonb NULL"];

const DOWN: &[&str] = &["ALTER TABLE runs DROP COLUMN inputs"];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, UP).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, DOWN).await
    }
}
