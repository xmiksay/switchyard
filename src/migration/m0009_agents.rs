//! m0009 — agents, skills, setup and results (roadmap Fáze 7).
//!
//! **Commands** gain `setup` (steps run in the workspace before the script), the mandatory
//! `output_schema` (JSON Schema of `$SY_RESULT`; `{}` for every command before it) and `state`
//! (declared read/write keys). **`command_setup_instances`** records the instances a command's
//! setup uses — only for `RESTRICT`; the steps themselves are the `setup` jsonb.
//! **`run_events.stream`** gains `agent` (an agent CLI's stream-json lines).

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0009_agents"
    }
}

const UP: &[&str] = &[
    "ALTER TABLE commands
        ADD COLUMN setup jsonb NOT NULL DEFAULT '[]',
        ADD COLUMN output_schema jsonb NOT NULL DEFAULT '{}',
        ADD COLUMN state jsonb NOT NULL DEFAULT '{}',
        ADD CONSTRAINT ck_commands_setup CHECK (jsonb_typeof(setup) = 'array'),
        ADD CONSTRAINT ck_commands_state CHECK (jsonb_typeof(state) = 'object')",
    "CREATE TABLE command_setup_instances (
        command_id  uuid NOT NULL REFERENCES commands(id) ON DELETE CASCADE,
        instance_id uuid NOT NULL REFERENCES instances(id) ON DELETE RESTRICT,
        PRIMARY KEY (command_id, instance_id)
    )",
    "ALTER TABLE run_events
        DROP CONSTRAINT run_events_stream_check,
        ADD CONSTRAINT run_events_stream_check CHECK (stream IN ('stdout', 'stderr', 'agent'))",
];

const DOWN: &[&str] = &[
    "ALTER TABLE run_events
        DROP CONSTRAINT run_events_stream_check,
        ADD CONSTRAINT run_events_stream_check CHECK (stream IN ('stdout', 'stderr'))",
    "DROP TABLE command_setup_instances",
    "ALTER TABLE commands DROP COLUMN setup, DROP COLUMN output_schema, DROP COLUMN state",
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
