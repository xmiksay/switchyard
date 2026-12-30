//! m0025 — the Errors section (#67) reads failures out of the tables that already record them;
//! these partial indexes keep its badge count and its newest-first pages to the failed rows
//! alone, however many succeeded — and the runs one to those that are not a test or a draft
//! (`store::error_events_sql`'s `NOT_A_TRY` repeats its predicate, so the planner can use it).
//! Strictly additive.

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0025_error_indexes"
    }
}

pub(crate) const UP: &[&str] = &[
    "CREATE INDEX ix_runs_failed ON runs (created_at)
        WHERE status IN ('failed', 'timed_out', 'interrupted', 'expired')
          AND channel <> 'test' AND NOT draft",
    "CREATE INDEX ix_schedule_firings_failed ON schedule_firings (fired_at)
        WHERE status IN ('refused', 'missed')",
    "CREATE INDEX ix_hook_deliveries_failed ON hook_deliveries (received_at)
        WHERE status IN ('failed', 'refused')",
];

const DOWN: &[&str] = &[
    "DROP INDEX ix_hook_deliveries_failed",
    "DROP INDEX ix_schedule_firings_failed",
    "DROP INDEX ix_runs_failed",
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
