//! m0030 — the run log's visibility predicate (`store::run::visibility_cond`) ORs every arm a
//! member has: `owner_id`, `initiator_user_id` and `agent_owner_id`; a space token's is
//! `initiator_token_id` alone (#80). The last two had no index, so a member's page and `COUNT(*)`
//! (and a space token's) could only scan the whole table; with them the planner ORs the indexes
//! (`BitmapOr`). That helps only a visibility made of those arms alone: a member whose claims add
//! arms (`endpoint.<slug>.review`, `agent.<slug>.read|write`, `hook|schedule.<slug>.review`) ORs in
//! predicates no index here serves, and their page and count still scan. Partial: most runs carry
//! neither column. Strictly additive.

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0030_run_visibility_indexes"
    }
}

const UP: &[&str] = &[
    "CREATE INDEX ix_runs_agent_owner_created_at ON runs (agent_owner_id, created_at)
        WHERE agent_owner_id IS NOT NULL",
    "CREATE INDEX ix_runs_initiator_token_created_at ON runs (initiator_token_id, created_at)
        WHERE initiator_token_id IS NOT NULL",
];

const DOWN: &[&str] = &[
    "DROP INDEX ix_runs_initiator_token_created_at",
    "DROP INDEX ix_runs_agent_owner_created_at",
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
