//! m0004 — the run log (`runs`, `run_calls`) and the script state store (`state_entries`).
//!
//! **`runs`** carry the scope of the endpoint they ran through (who may read them, identity §7),
//! `initiator_user_id` (the person who started the run — `NULL` for the CLI or a deleted user),
//! `initiator_token_id` (a space token that started it) and `endpoint_slug` (what
//! `endpoint.<slug>.review` matches; `NULL` for a hook's or schedule's run, which targets an
//! approved script directly — roadmap Fáze 3, its trigger in `caller_kind`/`caller_id`). A run is written when it starts (roadmap 2d): `status` is
//! its lifecycle (`running` until a terminal state; `queued` / `expired` arrive with commands),
//! `outcome` the finer result once it finished. `parent_run_id` makes the tree of a nested tool or
//! an `endpoint()` call; `review_lineage` holds the ancestors' space endpoints, whose reviewers
//! read the child too (O3). `deadline_at` is the watchdog; `cancel_requested_at` the request the
//! server's sweeper acts on. `trigger_event_id` is the hook delivery or schedule firing a run
//! serves (no FK: audit); `first_write_at` the first dispatch of a `write` api_call anywhere in
//! its tree, which ends a hook delivery's retries (Fáze 3, T7).
//!
//! **`state_entries`** are partitioned by scope: `UNIQUE NULLS NOT DISTINCT (owner_id, namespace,
//! key)` makes the space (`owner_id IS NULL`) one partition like any user's. `mode` decides which
//! of `value` (readable JSON) or `hash` (argon2id, write and compare only) is set; a `tombstone`
//! (neither) exists only in a draft layer (m0005). Versions come
//! from the global `state_entry_version` sequence, never `old + 1`, so a recreated entry never
//! reuses a version a stale `cas` could match (ABA). Expired rows are invisible to reads and
//! removed by the retention sweep, which the partial index serves.

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0004_runs_state"
    }
}

const UP: &[&str] = &[
    "CREATE TABLE runs (
        id                  uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
        scope_kind          text        NOT NULL CHECK (scope_kind IN ('space', 'user')),
        owner_id            uuid        NULL REFERENCES users(id) ON DELETE CASCADE,
        initiator_user_id   uuid        NULL REFERENCES users(id) ON DELETE SET NULL,
        endpoint_slug       text        NULL,
        tool_name           text        NOT NULL,
        target_kind         text        NOT NULL
                                        CHECK (target_kind IN ('api_call', 'script', 'endpoint')),
        target_slug         text        NOT NULL,
        caller_kind         text        NOT NULL
                                        CHECK (caller_kind IN ('session', 'oauth', 'idp_token', 'service_token', 'cli',
                                            'hook', 'schedule')),
        caller_id           text        NOT NULL,
        delegation          text        NULL
                                        CHECK (delegation IN ('session', 'mcp', 'idp_token', 'trigger')),
        delegation_subject  text        NULL,
        request_id          text        NOT NULL,
        execution_start     timestamptz NOT NULL,
        definition_snapshot jsonb       NOT NULL,
        definition_digest   text        NOT NULL,
        input_redacted      jsonb       NOT NULL,
        output_redacted     jsonb       NULL,
        status              text        NOT NULL
                                        CHECK (status IN ('queued', 'dispatched', 'running', 'succeeded', 'failed',
                                            'timed_out', 'cancelled', 'interrupted', 'expired')),
        outcome             text        NULL
                                        CHECK (outcome IN ('ok', 'partial', 'error', 'denied', 'budget_exceeded', 'timeout')),
        parent_run_id       uuid        NULL REFERENCES runs(id) ON DELETE CASCADE,
        channel             text        NOT NULL
                                        CHECK (channel IN ('mcp', 'http', 'test', 'cli', 'nested', 'script',
                                            'hook', 'schedule')),
        initiator_token_id  uuid        NULL REFERENCES service_tokens(id) ON DELETE SET NULL,
        review_lineage      jsonb       NOT NULL DEFAULT '[]',
        deadline_at         timestamptz NOT NULL,
        cancel_requested_at timestamptz NULL,
        trigger_event_id    uuid        NULL,
        first_write_at      timestamptz NULL,
        finished_at         timestamptz NULL,
        errors              jsonb       NULL,
        calls_made          integer     NOT NULL DEFAULT 0,
        bytes_in            bigint      NOT NULL DEFAULT 0,
        pages_fetched       integer     NOT NULL DEFAULT 0,
        budget_snapshot     jsonb       NULL,
        timings             jsonb       NULL,
        created_at          timestamptz NOT NULL DEFAULT now(),
        CONSTRAINT ck_runs_scope CHECK ((scope_kind = 'space') = (owner_id IS NULL)),
        CONSTRAINT ck_runs_finished CHECK ((status IN ('queued', 'dispatched', 'running')) = (finished_at IS NULL)),
        CONSTRAINT ck_runs_outcome CHECK (outcome IS NULL OR finished_at IS NOT NULL),
        CONSTRAINT ck_runs_endpoint CHECK (endpoint_slug IS NOT NULL OR target_kind = 'script')
    )",
    "CREATE INDEX ix_runs_trigger_event ON runs (trigger_event_id) WHERE trigger_event_id IS NOT NULL",
    "CREATE INDEX ix_runs_created_at ON runs (created_at)",
    "CREATE INDEX ix_runs_parent ON runs (parent_run_id)",
    "CREATE INDEX ix_runs_active ON runs (status) WHERE status IN ('queued', 'dispatched', 'running')",
    "CREATE INDEX ix_runs_owner_created_at ON runs (owner_id, created_at)",
    "CREATE INDEX ix_runs_initiator_created_at ON runs (initiator_user_id, created_at)",
    "CREATE INDEX ix_runs_endpoint_slug_created_at ON runs (endpoint_slug, created_at)",
    "CREATE TABLE run_calls (
        id                 uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
        run_id             uuid        NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
        seq                integer     NOT NULL,
        api_call_slug      text        NOT NULL,
        instance_slug      text        NULL,
        auth               text        NULL,
        service_slug       text        NOT NULL,
        method             text        NOT NULL,
        url_redacted       text        NOT NULL,
        headers_redacted   jsonb       NULL,
        body_redacted      jsonb       NULL,
        status_code        integer     NULL,
        response_bytes     bigint      NULL,
        response_truncated boolean     NOT NULL DEFAULT false,
        error              text        NULL,
        timings            jsonb       NULL,
        created_at         timestamptz NOT NULL DEFAULT now()
    )",
    "CREATE UNIQUE INDEX ux_run_calls_run_seq ON run_calls (run_id, seq)",
    "CREATE SEQUENCE state_entry_version AS bigint",
    "CREATE TABLE state_entries (
        scope_kind text        NOT NULL CHECK (scope_kind IN ('space', 'user')),
        owner_id   uuid        NULL REFERENCES users(id) ON DELETE CASCADE,
        namespace  text        NOT NULL,
        key        text        NOT NULL,
        mode       text        NOT NULL CHECK (mode IN ('value', 'hash', 'tombstone')),
        value      jsonb       NULL,
        hash       text        NULL,
        version    bigint      NOT NULL CHECK (version > 0),
        expires_at timestamptz NULL,
        created_at timestamptz NOT NULL DEFAULT now(),
        updated_at timestamptz NOT NULL DEFAULT now(),
        CONSTRAINT ck_state_entries_scope CHECK ((scope_kind = 'space') = (owner_id IS NULL)),
        CONSTRAINT ux_state_entries_address UNIQUE NULLS NOT DISTINCT (owner_id, namespace, key),
        CONSTRAINT ck_state_entries_mode CHECK (
            (mode = 'value' AND value IS NOT NULL AND hash IS NULL)
            OR (mode = 'hash' AND hash IS NOT NULL AND value IS NULL)
            OR (mode = 'tombstone' AND value IS NULL AND hash IS NULL))
    )",
    "CREATE INDEX ix_state_entries_expires_at ON state_entries (expires_at)
        WHERE expires_at IS NOT NULL",
];

const DOWN: &[&str] = &[
    "DROP TABLE state_entries",
    "DROP SEQUENCE state_entry_version",
    "DROP TABLE run_calls",
    "DROP TABLE runs",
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
