//! m0012 — a script's optional `output_schema` (roadmap Fáze 10, Rozhodnutí 10).
//!
//! **`scripts.output_schema`**: a JSON Schema the script's value must conform to at the end of a
//! run (`NULL` = no contract, every script before Fáze 10). A space script keeps it in its
//! version's content (`PackScript.output_schema`, left out when absent, so older hashes hold).

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0012_script_output_schema"
    }
}

const UP: &[&str] = &["ALTER TABLE scripts ADD COLUMN output_schema jsonb NULL"];

const DOWN: &[&str] = &["ALTER TABLE scripts DROP COLUMN output_schema"];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, UP).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, DOWN).await
    }
}
