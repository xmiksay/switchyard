//! m0006 — triggers (roadmap Fáze 3): `hooks` and their `hook_deliveries`, `schedules` and their
//! `schedule_firings`.
//!
//! **Triggers are not versioned** (approvals: a space hook or schedule is `admin`'s, changed at
//! once, like a space token); what they start is. Both target an approved **script** directly
//! (`script_id`, Rozhodnutí 3/O1). Deleting the script detaches the trigger (`SET NULL`), which
//! then reads as broken; an approval that breaks an enabled trigger still goes through and the
//! trigger carries the reason in `problems` (O2) — every fire while it is non-empty is refused.
//!
//! `hooks.secret` is sealed (AAD `hooks\0secret\0<id>`); an enabled hook must have one, a
//! disabled one need not (a plugin's hook arrives disabled, its installer fills the secret).
//! `verify` is the generic `{preset: hmac|token, …}` document (`model::trigger::Verify`).
//!
//! **Deliveries are the dispatcher's queue** (T12): a delivery is written before `202` goes out,
//! `pending` with its `next_attempt_at` until a run takes it; `UNIQUE (hook_id, delivery_id)` is
//! the dedupe, and for a hook whose signature covers no timestamp also the partial
//! `UNIQUE (hook_id, body_sha256)` (Rozhodnutí 3/O5: its id header is unsigned, so a captured
//! body re-sent under a new id is the same delivery). Both are unique keys, so the intake's
//! `ON CONFLICT DO NOTHING` is race-free. A finished delivery's body fingerprint outlives the
//! delivery's retention in `hook_seen_bodies` (hook, sha256, first day seen), so an old captured
//! body stays a duplicate; rotating the hook's secret clears them (old signatures no longer pass). **Firings** record every due time of a schedule once (`UNIQUE (schedule_id,
//! scheduled_for)`): `started` / `manual` with their run, `skipped` (overlap), `missed` (the
//! server was down), `refused` (a broken trigger, a gate that did not pass).

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0006_triggers"
    }
}

const UP: &[&str] = &[
    "CREATE TABLE hooks (
        id                uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
        slug              text        NOT NULL,
        scope_kind        text        NOT NULL CHECK (scope_kind IN ('space', 'user')),
        owner_id          uuid        NULL REFERENCES users(id) ON DELETE CASCADE,
        description       text        NULL,
        script_id         uuid        NULL REFERENCES scripts(id) ON DELETE SET NULL,
        verify            jsonb       NOT NULL,
        secret            jsonb       NULL,
        max_payload_bytes integer     NOT NULL DEFAULT 1048576 CHECK (max_payload_bytes > 0),
        max_concurrent    integer     NOT NULL DEFAULT 4 CHECK (max_concurrent BETWEEN 1 AND 64),
        max_pending       integer     NOT NULL DEFAULT 100 CHECK (max_pending BETWEEN 1 AND 10000),
        max_attempts      integer     NOT NULL DEFAULT 3 CHECK (max_attempts BETWEEN 1 AND 5),
        enabled           boolean     NOT NULL DEFAULT false,
        problems          jsonb       NOT NULL DEFAULT '[]',
        source_plugin_id  uuid        NULL REFERENCES plugins(id) ON DELETE RESTRICT,
        created_by        uuid        NULL REFERENCES users(id) ON DELETE SET NULL,
        created_at        timestamptz NOT NULL DEFAULT now(),
        updated_at        timestamptz NOT NULL DEFAULT now(),
        CONSTRAINT ck_hooks_scope CHECK ((scope_kind = 'space') = (owner_id IS NULL)),
        CONSTRAINT ck_hooks_enabled CHECK (NOT enabled OR secret IS NOT NULL),
        CONSTRAINT ux_hooks_slug UNIQUE (slug)
    )",
    "COMMENT ON COLUMN hooks.secret IS 'sealed'",
    "CREATE TABLE hook_deliveries (
        id              uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
        hook_id         uuid        NOT NULL REFERENCES hooks(id) ON DELETE CASCADE,
        delivery_id     text        NOT NULL,
        event_type      text        NULL,
        received_at     timestamptz NOT NULL DEFAULT now(),
        headers         jsonb       NOT NULL,
        body            jsonb       NOT NULL,
        status          text        NOT NULL DEFAULT 'pending'
                                    CHECK (status IN ('pending', 'running', 'succeeded', 'failed', 'refused')),
        attempts        integer     NOT NULL DEFAULT 0,
        next_attempt_at timestamptz NULL,
        run_id          uuid        NULL REFERENCES runs(id) ON DELETE SET NULL,
        error           text        NULL,
        finished_at     timestamptz NULL,
        body_sha256     text        NULL,
        CONSTRAINT ux_hook_deliveries_id UNIQUE (hook_id, delivery_id)
    )",
    "CREATE UNIQUE INDEX ux_hook_deliveries_body ON hook_deliveries (hook_id, body_sha256)
        WHERE body_sha256 IS NOT NULL",
    "CREATE INDEX ix_hook_deliveries_due ON hook_deliveries (next_attempt_at)
        WHERE status = 'pending'",
    "CREATE INDEX ix_hook_deliveries_received ON hook_deliveries (hook_id, received_at)",
    "CREATE TABLE hook_seen_bodies (
        hook_id     uuid NOT NULL REFERENCES hooks(id) ON DELETE CASCADE,
        body_sha256 text NOT NULL,
        first_seen  date NOT NULL,
        PRIMARY KEY (hook_id, body_sha256)
    )",
    "CREATE TABLE schedules (
        id               uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
        slug             text        NOT NULL,
        scope_kind       text        NOT NULL CHECK (scope_kind IN ('space', 'user')),
        owner_id         uuid        NULL REFERENCES users(id) ON DELETE CASCADE,
        description      text        NULL,
        script_id        uuid        NULL REFERENCES scripts(id) ON DELETE SET NULL,
        args             jsonb       NOT NULL DEFAULT '{}',
        cron             text        NOT NULL,
        timezone         text        NOT NULL DEFAULT 'UTC',
        enabled          boolean     NOT NULL DEFAULT false,
        next_run_at      timestamptz NULL,
        problems         jsonb       NOT NULL DEFAULT '[]',
        source_plugin_id uuid        NULL REFERENCES plugins(id) ON DELETE RESTRICT,
        created_by       uuid        NULL REFERENCES users(id) ON DELETE SET NULL,
        created_at       timestamptz NOT NULL DEFAULT now(),
        updated_at       timestamptz NOT NULL DEFAULT now(),
        CONSTRAINT ck_schedules_scope CHECK ((scope_kind = 'space') = (owner_id IS NULL)),
        CONSTRAINT ck_schedules_enabled CHECK (enabled = (next_run_at IS NOT NULL)),
        CONSTRAINT ux_schedules_slug UNIQUE (slug)
    )",
    "CREATE INDEX ix_schedules_due ON schedules (next_run_at) WHERE enabled",
    "CREATE TABLE schedule_firings (
        id            uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
        schedule_id   uuid        NOT NULL REFERENCES schedules(id) ON DELETE CASCADE,
        scheduled_for timestamptz NOT NULL,
        fired_at      timestamptz NOT NULL DEFAULT now(),
        status        text        NOT NULL
                                  CHECK (status IN ('started', 'skipped', 'missed', 'refused', 'manual')),
        run_id        uuid        NULL REFERENCES runs(id) ON DELETE SET NULL,
        error         text        NULL,
        CONSTRAINT ux_schedule_firings_due UNIQUE (schedule_id, scheduled_for)
    )",
    "CREATE INDEX ix_schedule_firings_fired ON schedule_firings (schedule_id, fired_at)",
    "CREATE UNIQUE INDEX ux_grants_trigger ON grants (user_id) WHERE kind = 'trigger'",
];

const DOWN: &[&str] = &[
    "DROP INDEX ux_grants_trigger",
    "DROP TABLE schedule_firings",
    "DROP TABLE schedules",
    "DROP TABLE hook_seen_bodies",
    "DROP TABLE hook_deliveries",
    "DROP TABLE hooks",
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
