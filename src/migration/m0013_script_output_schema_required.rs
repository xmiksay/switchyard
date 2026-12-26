//! m0013 — a script's `output_schema` is mandatory (roadmap Fáze 11).
//!
//! Every script declares the shape of its value ("everything has a defined input and output");
//! `{}` accepts any value. The service was never deployed with m0012's nullable column and the
//! database is recreated on switch-over, so there is no backfill: a dev database holding scripts
//! (or script versions) without one needs `make db-reset`.

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0013_script_output_schema_required"
    }
}

const UP: &[&str] = &["ALTER TABLE scripts ALTER COLUMN output_schema SET NOT NULL"];

const DOWN: &[&str] = &["ALTER TABLE scripts ALTER COLUMN output_schema DROP NOT NULL"];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, UP).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, DOWN).await
    }
}
