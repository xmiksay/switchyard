//! m0011 — the k8s Job runner (roadmap Fáze 9, Rozhodnutí 9).
//!
//! **`runners`** gain `kind = 'k8s'`: the one global pool the server keeps from its environment
//! (`SY_K8S_*`) as a system row — space only, no token (`token_hash` NULL exactly for it), at
//! most one (`ux_runners_k8s`). Runs leased to a Job point at it (`runs.runner_id`); the Job
//! itself is in `runs.exec.runner.job`.
//! **`commands.runner_image`**: the image a command runs in on the k8s pool (in the version's
//! hash; space only). An agent keeps it in its `spec` (`runner.image`), no column.

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0011_k8s"
    }
}

const UP: &[&str] = &[
    "ALTER TABLE runners
        DROP CONSTRAINT runners_kind_check,
        ADD CONSTRAINT runners_kind_check CHECK (kind IN ('daemon', 'k8s'))",
    "ALTER TABLE runners ALTER COLUMN token_hash DROP NOT NULL",
    "ALTER TABLE runners ADD CONSTRAINT ck_runners_k8s CHECK (
        (kind = 'daemon') = (token_hash IS NOT NULL)
        AND (kind = 'daemon' OR scope_kind = 'space'))",
    "CREATE UNIQUE INDEX ux_runners_k8s ON runners (kind) WHERE kind = 'k8s'",
    "ALTER TABLE commands ADD COLUMN runner_image text NULL",
    "ALTER TABLE commands ADD CONSTRAINT ck_commands_runner_image
        CHECK (runner_image IS NULL OR scope_kind = 'space')",
];

const DOWN: &[&str] = &[
    "ALTER TABLE commands DROP CONSTRAINT ck_commands_runner_image",
    "ALTER TABLE commands DROP COLUMN runner_image",
    "DELETE FROM runners WHERE kind = 'k8s'",
    "DROP INDEX ux_runners_k8s",
    "ALTER TABLE runners DROP CONSTRAINT ck_runners_k8s",
    "ALTER TABLE runners ALTER COLUMN token_hash SET NOT NULL",
    "ALTER TABLE runners
        DROP CONSTRAINT runners_kind_check,
        ADD CONSTRAINT runners_kind_check CHECK (kind IN ('daemon'))",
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
