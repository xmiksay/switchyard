//! m0010 — agent sessions (roadmap Fáze 8).
//!
//! **`run_events.stream`** gains `chat` (the runner's `agent::chat::ChatItem`s of an agent run)
//! and `input` (the messages the server sent into a session).

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0010_agent_sessions"
    }
}

const UP: &[&str] = &["ALTER TABLE run_events
        DROP CONSTRAINT run_events_stream_check,
        ADD CONSTRAINT run_events_stream_check
            CHECK (stream IN ('stdout', 'stderr', 'agent', 'chat', 'input'))"];

const DOWN: &[&str] = &[
    "DELETE FROM run_events WHERE stream IN ('chat', 'input')",
    "ALTER TABLE run_events
        DROP CONSTRAINT run_events_stream_check,
        ADD CONSTRAINT run_events_stream_check CHECK (stream IN ('stdout', 'stderr', 'agent'))",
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
