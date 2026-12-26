//! m0008 — runners (roadmap Fáze 6).
//!
//! **`runners`**: a registered daemon of one scope (`admin` registers the space's, a member their
//! own, Rozhodnutí 6/O5) with the labels the server gave it. Its token is never stored readable:
//! `token_hash` is `sha256(token)`, `token_prefix` tells tokens apart. A token renewed over the
//! WebSocket (sliding `token_expires_at`, R6/O3) waits in `pending_token_hash` until the runner acks
//! it; until then both work. Not versioned, not a reference target (commands select by labels).
//!
//! **`runs`** gain the lease (R6/T3): `runner_id` (`SET NULL`: the run keeps `exec.runner` for the
//! audit), `lease_id`, `lease_expires_at` (renewed by heartbeats; past it the run is
//! `interrupted`). **`run_events`** hold a command's live output, masked, line by line.

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0008_runners"
    }
}

const UP: &[&str] = &[
    "CREATE TABLE runners (
        id                       uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
        name                     text        NOT NULL,
        scope_kind               text        NOT NULL CHECK (scope_kind IN ('space', 'user')),
        owner_id                 uuid        NULL REFERENCES users(id) ON DELETE CASCADE,
        kind                     text        NOT NULL DEFAULT 'daemon' CHECK (kind IN ('daemon')),
        labels                   jsonb       NOT NULL DEFAULT '[]',
        token_hash               text        NOT NULL,
        token_prefix             text        NOT NULL,
        token_expires_at         timestamptz NULL,
        pending_token_hash       text        NULL,
        pending_token_expires_at timestamptz NULL,
        revoked_at               timestamptz NULL,
        created_by               uuid        NULL REFERENCES users(id) ON DELETE SET NULL,
        created_at               timestamptz NOT NULL DEFAULT now(),
        updated_at               timestamptz NOT NULL DEFAULT now(),
        last_seen_at             timestamptz NULL,
        last_hello               jsonb       NULL,
        CONSTRAINT ck_runners_scope CHECK ((scope_kind = 'space') = (owner_id IS NULL)),
        CONSTRAINT ck_runners_labels CHECK (jsonb_typeof(labels) = 'array')
    )",
    "COMMENT ON COLUMN runners.token_hash IS 'sha256 of the runner token, never the token'",
    "CREATE UNIQUE INDEX ux_runners_name ON runners (owner_id, name) NULLS NOT DISTINCT",
    "CREATE UNIQUE INDEX ux_runners_token ON runners (token_hash)",
    "CREATE UNIQUE INDEX ux_runners_pending_token ON runners (pending_token_hash)",
    "ALTER TABLE runs
        ADD COLUMN runner_id        uuid        NULL REFERENCES runners(id) ON DELETE SET NULL,
        ADD COLUMN lease_id         uuid        NULL,
        ADD COLUMN lease_expires_at timestamptz NULL",
    "CREATE UNIQUE INDEX ux_runs_lease ON runs (lease_id)",
    "CREATE INDEX ix_runs_lease_expiry ON runs (lease_expires_at)
        WHERE lease_id IS NOT NULL AND status IN ('dispatched', 'running')",
    "CREATE INDEX ix_runs_runner ON runs (runner_id)",
    "CREATE TABLE run_events (
        run_id     uuid        NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
        seq        integer     NOT NULL,
        stream     text        NOT NULL CHECK (stream IN ('stdout', 'stderr')),
        line       text        NOT NULL,
        created_at timestamptz NOT NULL DEFAULT now(),
        PRIMARY KEY (run_id, seq)
    )",
];

const DOWN: &[&str] = &[
    "DROP TABLE run_events",
    "DROP INDEX ix_runs_runner",
    "DROP INDEX ix_runs_lease_expiry",
    "DROP INDEX ux_runs_lease",
    "ALTER TABLE runs DROP COLUMN runner_id, DROP COLUMN lease_id, DROP COLUMN lease_expires_at",
    "DROP TABLE runners",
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
