//! m0010 — agent sessions (roadmap Fáze 8).
//!
//! **`agent_sessions`**: one interactive agent conversation across its runs (its id is its first
//! run's). `phase` (`starting` → `working` ⇄ `waiting_input` → `ended`) is the session's, not the
//! run's: a run waiting for input is still `running` for leases, tokens and limits. A
//! continuation (`--resume`) is a new run on the runner holding the workspace (`runner_id`), while
//! `resumable_until` lasts and only for the same definition (`definition_digest`).
//! **`agent_messages`**: every message into a session in order (`seq` 0 is the opening prompt),
//! its author, when it reached the process and what its turn cost (`cost_usd`, the author's for
//! the daily limits). **`runs.session_id`** ties a run to its session.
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

const UP: &[&str] = &[
    "ALTER TABLE run_events
        DROP CONSTRAINT run_events_stream_check,
        ADD CONSTRAINT run_events_stream_check
            CHECK (stream IN ('stdout', 'stderr', 'agent', 'chat', 'input'))",
    "CREATE TABLE agent_sessions (
        id                uuid          PRIMARY KEY,
        scope_kind        text          NOT NULL CHECK (scope_kind IN ('space', 'user')),
        owner_id          uuid          NULL REFERENCES users(id) ON DELETE CASCADE,
        agent_slug        text          NOT NULL,
        definition_digest text          NOT NULL,
        draft             boolean       NOT NULL DEFAULT false,
        started_by        uuid          NULL REFERENCES users(id) ON DELETE SET NULL,
        started_by_script text          NULL,
        cli_session_id    text          NULL,
        runner_id         uuid          NULL REFERENCES runners(id) ON DELETE SET NULL,
        current_run_id    uuid          NULL REFERENCES runs(id) ON DELETE SET NULL,
        phase             text          NOT NULL
            CHECK (phase IN ('starting', 'working', 'waiting_input', 'ended')),
        ended_by          text          NULL,
        turns             integer       NOT NULL DEFAULT 0,
        cost_usd          numeric(12, 6) NOT NULL DEFAULT 0,
        idle_timeout_ms   bigint        NOT NULL,
        workspace_ttl_ms  bigint        NOT NULL,
        idle_deadline_at  timestamptz   NULL,
        resumable_until   timestamptz   NULL,
        last_text         text          NULL,
        created_at        timestamptz   NOT NULL DEFAULT now(),
        updated_at        timestamptz   NOT NULL DEFAULT now(),
        CONSTRAINT ck_agent_sessions_scope CHECK ((scope_kind = 'space') = (owner_id IS NULL))
    )",
    "CREATE INDEX ix_agent_sessions_agent ON agent_sessions (agent_slug, created_at)",
    "CREATE INDEX ix_agent_sessions_ended ON agent_sessions (updated_at) WHERE phase = 'ended'",
    "CREATE INDEX ix_agent_sessions_run ON agent_sessions (current_run_id)",
    "CREATE TABLE agent_messages (
        id             uuid          PRIMARY KEY DEFAULT gen_random_uuid(),
        session_id     uuid          NOT NULL REFERENCES agent_sessions(id) ON DELETE CASCADE,
        run_id         uuid          NULL REFERENCES runs(id) ON DELETE SET NULL,
        seq            integer       NOT NULL,
        author_kind    text          NOT NULL CHECK (author_kind IN ('user', 'script')),
        author_user_id uuid          NULL REFERENCES users(id) ON DELETE SET NULL,
        author_run_id  uuid          NULL REFERENCES runs(id) ON DELETE SET NULL,
        author_script  text          NULL,
        text           text          NOT NULL,
        delivered_at   timestamptz   NULL,
        answered_turn  integer       NULL,
        cost_usd       numeric(12, 6) NULL,
        created_at     timestamptz   NOT NULL DEFAULT now(),
        CONSTRAINT ux_agent_messages_seq UNIQUE (session_id, seq),
        CONSTRAINT ck_agent_messages_text CHECK (octet_length(text) <= 32768)
    )",
    "CREATE INDEX ix_agent_messages_author ON agent_messages (author_user_id, created_at)",
    "CREATE INDEX ix_agent_messages_pending ON agent_messages (session_id, seq)
        WHERE delivered_at IS NULL",
    "ALTER TABLE runs ADD COLUMN session_id uuid NULL
        REFERENCES agent_sessions(id) ON DELETE SET NULL",
    "CREATE INDEX ix_runs_session ON runs (session_id) WHERE session_id IS NOT NULL",
];

const DOWN: &[&str] = &[
    "DROP INDEX ix_runs_session",
    "ALTER TABLE runs DROP COLUMN session_id",
    "DROP TABLE agent_messages",
    "DROP TABLE agent_sessions",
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
