//! m0031 — agent memory (issue #65): one Markdown file per memory of an agent, kept across runs,
//! and the log of every change to it.
//!
//! **Keyed by the agent's slug, no foreign key to `agents`:** a draft of a never-approved space
//! agent has no row, yet its draft runs keep memory in their draft layer. Slugs are unique across
//! scopes; an agent's deletion forgets its live memory and log by a row trigger (like m0020's
//! tags), so an agent created again under the slug starts empty. A live write key-share-locks the
//! agent's row (`store::memory_write`), so no write lands after that trigger — hence the live
//! index is `(agent_slug, file)` without the owner: one slug is one agent at any time.
//!
//! **Draft layers** (`layer`, a pending version, space only) overlay the live files like script
//! state's: a layer row wins, a layer tombstone hides the live file. A layer goes with its
//! version (`ON DELETE CASCADE` on a withdrawal) and with every decision, takeover and author
//! deletion (`store::state_layers::drop_layers`).
//!
//! **`content` is masked text**, `NULL` for a tombstone (a deleted file keeps its version so a
//! recreation continues it). A change row keeps both sides of the change (masked) for the UI's
//! diff and who acknowledged it; `run_id` and `user_id` have no foreign key — the record outlives
//! both. `before_live` marks a draft layer's change whose `before` is the live file it read
//! through to: a reader of the layer alone never sees that text. Acknowledged rows go with
//! `SY_RETENTION_DAYS`; unread ones stay.

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0031_agent_memory"
    }
}

const UP: &[&str] = &[
    "CREATE TABLE agent_memory_files (
        id              uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
        scope_kind      text        NOT NULL CHECK (scope_kind IN ('space', 'user')),
        owner_id        uuid        NULL REFERENCES users(id) ON DELETE CASCADE,
        agent_slug      text        NOT NULL,
        layer           uuid        NULL REFERENCES versions(id) ON DELETE CASCADE,
        file            text        NOT NULL CHECK (file ~ '^[a-z0-9][a-z0-9_-]{0,63}$'),
        content         text        NULL,
        h1              text        NULL,
        bytes           integer     NOT NULL DEFAULT 0,
        version         bigint      NOT NULL CHECK (version >= 1),
        conflict        boolean     NOT NULL DEFAULT false,
        updated_at      timestamptz NOT NULL DEFAULT now(),
        updated_by_run  uuid        NULL,
        updated_by_user uuid        NULL REFERENCES users(id) ON DELETE SET NULL,
        deleted_at      timestamptz NULL,
        CONSTRAINT ck_amf_scope CHECK ((scope_kind = 'space') = (owner_id IS NULL)),
        CONSTRAINT ck_amf_layer CHECK (layer IS NULL OR scope_kind = 'space'),
        CONSTRAINT ck_amf_tomb CHECK ((deleted_at IS NULL) = (content IS NOT NULL AND h1 IS NOT NULL)),
        CONSTRAINT ck_amf_conflict CHECK (NOT conflict OR deleted_at IS NULL)
    )",
    "CREATE UNIQUE INDEX ux_amf_live ON agent_memory_files (agent_slug, file) WHERE layer IS NULL",
    "CREATE UNIQUE INDEX ux_amf_layer ON agent_memory_files (agent_slug, layer, file)
        WHERE layer IS NOT NULL",
    // `drop_layers` and the versions' `ON DELETE CASCADE` delete by layer alone.
    "CREATE INDEX ix_amf_layer ON agent_memory_files (layer) WHERE layer IS NOT NULL",
    "CREATE INDEX ix_amf_conflict ON agent_memory_files (scope_kind, owner_id)
        WHERE conflict AND layer IS NULL",
    "CREATE TABLE agent_memory_changes (
        id              bigint      GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
        at              timestamptz NOT NULL DEFAULT now(),
        scope_kind      text        NOT NULL CHECK (scope_kind IN ('space', 'user')),
        owner_id        uuid        NULL REFERENCES users(id) ON DELETE CASCADE,
        agent_slug      text        NOT NULL,
        layer           uuid        NULL REFERENCES versions(id) ON DELETE CASCADE,
        file            text        NOT NULL,
        kind            text        NOT NULL CHECK (kind IN ('create', 'update', 'delete', 'conflict')),
        version         bigint      NOT NULL,
        base_version    bigint      NULL,
        run_id          uuid        NULL,
        user_id         uuid        NULL,
        h1_before       text        NULL,
        h1_after        text        NULL,
        before          text        NULL,
        after           text        NULL,
        before_live     boolean     NOT NULL DEFAULT false,
        acknowledged_by uuid        NULL,
        acknowledged_at timestamptz NULL,
        CONSTRAINT ck_amc_scope CHECK ((scope_kind = 'space') = (owner_id IS NULL)),
        CONSTRAINT ck_amc_ack CHECK ((acknowledged_by IS NULL) = (acknowledged_at IS NULL)),
        CONSTRAINT ck_amc_who CHECK ((run_id IS NULL) <> (user_id IS NULL))
    )",
    "CREATE INDEX ix_amc_agent ON agent_memory_changes (agent_slug, id)",
    "CREATE INDEX ix_amc_unread ON agent_memory_changes (agent_slug, id)
        WHERE acknowledged_at IS NULL AND layer IS NULL",
    "CREATE INDEX ix_amc_layer ON agent_memory_changes (layer) WHERE layer IS NOT NULL",
    "CREATE INDEX ix_amc_acked_at ON agent_memory_changes (at) WHERE acknowledged_at IS NOT NULL",
    "CREATE FUNCTION sy_forget_agent_memory() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN
            DELETE FROM agent_memory_files WHERE agent_slug = OLD.slug AND layer IS NULL;
            DELETE FROM agent_memory_changes WHERE agent_slug = OLD.slug AND layer IS NULL;
            RETURN OLD;
        END $$",
    "CREATE TRIGGER tg_agents_forget_memory AFTER DELETE ON agents FOR EACH ROW
        EXECUTE FUNCTION sy_forget_agent_memory()",
];

const DOWN: &[&str] = &[
    "DROP FUNCTION sy_forget_agent_memory() CASCADE",
    "DROP TABLE agent_memory_changes",
    "DROP TABLE agent_memory_files",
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
