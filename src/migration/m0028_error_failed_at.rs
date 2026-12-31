//! m0028 — the Errors section dates a failure by when it failed (#88): a run by
//! `COALESCE(finished_at, created_at)`, a delivery by `COALESCE(finished_at, received_at)`.
//! m0025's partial indexes keyed the newest-first page on the start; these replace them with
//! the same predicates (the failed statuses as literal SQL, which `store::error_events_sql`
//! repeats so a generic prepared plan can prove them) over the new expressions. The firings
//! index stays: a failed firing never runs, so it fails when it fires (`fired_at`).

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0028_error_failed_at"
    }
}

pub(crate) const UP: &[&str] = &[
    "DROP INDEX ix_runs_failed",
    "CREATE INDEX ix_runs_failed ON runs ((COALESCE(finished_at, created_at)))
        WHERE status IN ('failed', 'timed_out', 'interrupted', 'expired')
          AND channel <> 'test' AND NOT draft",
    "DROP INDEX ix_hook_deliveries_failed",
    "CREATE INDEX ix_hook_deliveries_failed ON hook_deliveries
        ((COALESCE(finished_at, received_at)))
        WHERE status IN ('failed', 'refused')",
];

const DOWN: &[&str] = &[
    "DROP INDEX ix_hook_deliveries_failed",
    "CREATE INDEX ix_hook_deliveries_failed ON hook_deliveries (received_at)
        WHERE status IN ('failed', 'refused')",
    "DROP INDEX ix_runs_failed",
    "CREATE INDEX ix_runs_failed ON runs (created_at)
        WHERE status IN ('failed', 'timed_out', 'interrupted', 'expired')
          AND channel <> 'test' AND NOT draft",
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
