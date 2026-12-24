//! m0003 — endpoints: an **explicit list** of items (roadmap 2b; tag expressions are gone), its
//! aliases, write ceiling, budgets, and the service-token grants that name it.
//!
//! **`endpoint_items`** are whole instances (every method of the instance's service, minus what
//! the write ceiling filters out) and scripts. `endpoint` (nested endpoints, 2d) and `command`
//! (Fáze 4) are reserved kinds. The item's target is `ON DELETE RESTRICT`: deleting an instance or
//! script an endpoint lists fails with a reference error, so an endpoint never shrinks silently.
//!
//! **`endpoint_aliases`** rename one tool: a `method` (instance + api_call) or a `script`.

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0003_endpoints"
    }
}

const UP: &[&str] = &[
    "CREATE TABLE endpoints (
        id               uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
        scope_kind       text        NOT NULL CHECK (scope_kind IN ('space', 'user')),
        owner_id         uuid        NULL REFERENCES users(id) ON DELETE CASCADE,
        slug             text        NOT NULL,
        write_ceiling    text        NOT NULL DEFAULT 'read' CHECK (write_ceiling IN ('read', 'write')),
        budgets          jsonb       NOT NULL DEFAULT '{}',
        instructions     text        NULL,
        enabled          boolean     NOT NULL DEFAULT true,
        source_plugin_id uuid        NULL REFERENCES plugins(id) ON DELETE RESTRICT,
        created_at       timestamptz NOT NULL DEFAULT now(),
        updated_at       timestamptz NOT NULL DEFAULT now(),
        CONSTRAINT ck_endpoints_scope CHECK ((scope_kind = 'space') = (owner_id IS NULL)),
        CONSTRAINT ck_endpoints_reserved_slug CHECK (slug NOT IN ('agents', 'runs', 'openapi'))
    )",
    "CREATE UNIQUE INDEX ux_endpoints_slug ON endpoints (slug)",
    "CREATE INDEX ix_endpoints_owner ON endpoints (owner_id)",
    "CREATE TABLE endpoint_items (
        id          uuid    PRIMARY KEY DEFAULT gen_random_uuid(),
        endpoint_id uuid    NOT NULL REFERENCES endpoints(id) ON DELETE CASCADE,
        position    integer NOT NULL,
        kind        text    NOT NULL CHECK (kind IN ('instance', 'script', 'endpoint', 'command')),
        instance_id uuid    NULL REFERENCES instances(id) ON DELETE RESTRICT,
        script_id   uuid    NULL REFERENCES scripts(id) ON DELETE RESTRICT,
        CONSTRAINT ck_endpoint_items_target CHECK (
            (kind = 'instance' AND instance_id IS NOT NULL AND script_id IS NULL)
            OR (kind = 'script' AND script_id IS NOT NULL AND instance_id IS NULL))
    )",
    "CREATE UNIQUE INDEX ux_endpoint_items_instance ON endpoint_items (endpoint_id, instance_id)",
    "CREATE UNIQUE INDEX ux_endpoint_items_script ON endpoint_items (endpoint_id, script_id)",
    "CREATE TABLE endpoint_aliases (
        id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
        endpoint_id uuid NOT NULL REFERENCES endpoints(id) ON DELETE CASCADE,
        target_kind text NOT NULL CHECK (target_kind IN ('method', 'script')),
        instance_id uuid NULL REFERENCES instances(id) ON DELETE CASCADE,
        api_call_id uuid NULL REFERENCES api_calls(id) ON DELETE CASCADE,
        script_id   uuid NULL REFERENCES scripts(id) ON DELETE CASCADE,
        alias       text NOT NULL,
        CONSTRAINT ck_endpoint_aliases_target CHECK (
            (target_kind = 'method' AND instance_id IS NOT NULL AND api_call_id IS NOT NULL
                AND script_id IS NULL)
            OR (target_kind = 'script' AND script_id IS NOT NULL AND instance_id IS NULL
                AND api_call_id IS NULL))
    )",
    "CREATE UNIQUE INDEX ux_endpoint_aliases_endpoint_alias ON endpoint_aliases (endpoint_id, alias)",
    "CREATE UNIQUE INDEX ux_endpoint_aliases_endpoint_target
        ON endpoint_aliases (endpoint_id, instance_id, api_call_id, script_id) NULLS NOT DISTINCT",
    "CREATE TABLE service_token_endpoints (
        service_token_id uuid NOT NULL REFERENCES service_tokens(id) ON DELETE CASCADE,
        endpoint_id      uuid NOT NULL REFERENCES endpoints(id) ON DELETE CASCADE,
        PRIMARY KEY (service_token_id, endpoint_id)
    )",
];

const DOWN: &[&str] = &[
    "DROP TABLE service_token_endpoints",
    "DROP TABLE endpoint_aliases",
    "DROP TABLE endpoint_items",
    "DROP TABLE endpoints",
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
