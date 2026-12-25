//! m0007 — commands (roadmap Fáze 4): a program the server runs as a tool.
//!
//! **`commands`** holds the approved space definition (live tables hold only approved space
//! state) or a personal one: the `script` (a `jsonb` array of shell lines, Fáze 6/O1), the static
//! `env` (not a secret — versioned and shown in every diff), the mandatory `runner_labels`
//! selector (Fáze 6: a command runs only on a runner) and the mandatory limits. There is no
//! `access` column: every command is a write (Rozhodnutí 4/O3).
//!
//! **`command_params`** are its typed inputs (environment variables of the script) with a `pattern`;
//! **`command_env_from`** maps a variable to the instance whose raw credential it receives
//! (`RESTRICT`: an instance a command uses cannot be deleted); **`script_commands`** is a
//! script's `command()` manifest. An endpoint lists a command as an item (`endpoint_items.kind =
//! 'command'`, reserved since m0003) and may alias it; a run records `target_kind = 'command'` and
//! what the process did in `runs.exec` (never a secret: credentials reach the process only
//! through its environment).

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0007_commands"
    }
}

const UP: &[&str] = &[
    "CREATE TABLE commands (
        id               uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
        scope_kind       text        NOT NULL CHECK (scope_kind IN ('space', 'user')),
        owner_id         uuid        NULL REFERENCES users(id) ON DELETE CASCADE,
        slug             text        NOT NULL,
        version_id       uuid        NULL REFERENCES versions(id) ON DELETE RESTRICT,
        description      text        NULL,
        script           jsonb       NOT NULL,
        env              jsonb       NOT NULL DEFAULT '{}',
        runner_labels    jsonb       NOT NULL,
        max_duration_ms  integer     NOT NULL CHECK (max_duration_ms BETWEEN 1000 AND 86400000),
        queue_ttl_ms     integer     NOT NULL CHECK (queue_ttl_ms BETWEEN 1000 AND 3600000),
        max_output_bytes integer     NOT NULL DEFAULT 65536
                                     CHECK (max_output_bytes BETWEEN 1024 AND 16777216),
        source_plugin_id uuid        NULL REFERENCES plugins(id) ON DELETE RESTRICT,
        created_at       timestamptz NOT NULL DEFAULT now(),
        updated_at       timestamptz NOT NULL DEFAULT now(),
        CONSTRAINT ck_commands_scope CHECK ((scope_kind = 'space') = (owner_id IS NULL)),
        CONSTRAINT ck_commands_version CHECK ((scope_kind = 'user') = (version_id IS NULL)),
        CONSTRAINT ck_commands_script CHECK (jsonb_typeof(script) = 'array'
            AND jsonb_array_length(script) BETWEEN 1 AND 200),
        CONSTRAINT ck_commands_runner CHECK (jsonb_typeof(runner_labels) = 'array')
    )",
    "CREATE UNIQUE INDEX ux_commands_slug ON commands (slug)",
    "CREATE TABLE command_params (
        id            uuid    PRIMARY KEY DEFAULT gen_random_uuid(),
        command_id    uuid    NOT NULL REFERENCES commands(id) ON DELETE CASCADE,
        name          text    NOT NULL,
        data_type     text    NOT NULL
                              CHECK (data_type IN ('string', 'integer', 'number', 'boolean', 'array')),
        required      boolean NOT NULL DEFAULT false,
        default_value jsonb   NULL,
        enum_values   jsonb   NULL,
        position      integer NOT NULL,
        description   text    NOT NULL DEFAULT '',
        pattern       text    NULL,
        CONSTRAINT ux_command_params_name UNIQUE (command_id, name)
    )",
    "CREATE TABLE command_env_from (
        command_id  uuid NOT NULL REFERENCES commands(id) ON DELETE CASCADE,
        var         text NOT NULL,
        instance_id uuid NOT NULL REFERENCES instances(id) ON DELETE RESTRICT,
        PRIMARY KEY (command_id, var)
    )",
    "CREATE TABLE script_commands (
        script_id  uuid NOT NULL REFERENCES scripts(id) ON DELETE CASCADE,
        command_id uuid NOT NULL REFERENCES commands(id) ON DELETE RESTRICT,
        PRIMARY KEY (script_id, command_id)
    )",
    "ALTER TABLE endpoint_items
        ADD COLUMN command_id uuid NULL REFERENCES commands(id) ON DELETE RESTRICT,
        DROP CONSTRAINT ck_endpoint_items_target,
        ADD CONSTRAINT ck_endpoint_items_target CHECK (
            (kind = 'instance' AND instance_id IS NOT NULL AND script_id IS NULL
                AND nested_endpoint_id IS NULL AND command_id IS NULL)
            OR (kind = 'script' AND script_id IS NOT NULL AND instance_id IS NULL
                AND nested_endpoint_id IS NULL AND command_id IS NULL)
            OR (kind = 'endpoint' AND nested_endpoint_id IS NOT NULL AND instance_id IS NULL
                AND script_id IS NULL AND command_id IS NULL)
            OR (kind = 'command' AND command_id IS NOT NULL AND instance_id IS NULL
                AND script_id IS NULL AND nested_endpoint_id IS NULL))",
    "CREATE UNIQUE INDEX ux_endpoint_items_command ON endpoint_items (endpoint_id, command_id)",
    "ALTER TABLE endpoint_aliases
        ADD COLUMN command_id uuid NULL REFERENCES commands(id) ON DELETE CASCADE,
        DROP CONSTRAINT endpoint_aliases_target_kind_check,
        ADD CONSTRAINT endpoint_aliases_target_kind_check
            CHECK (target_kind IN ('method', 'script', 'endpoint_tool', 'command')),
        DROP CONSTRAINT ck_endpoint_aliases_target,
        ADD CONSTRAINT ck_endpoint_aliases_target CHECK (
            (target_kind = 'method' AND instance_id IS NOT NULL AND api_call_id IS NOT NULL
                AND script_id IS NULL AND nested_endpoint_id IS NULL AND tool IS NULL
                AND command_id IS NULL)
            OR (target_kind = 'script' AND script_id IS NOT NULL AND instance_id IS NULL
                AND api_call_id IS NULL AND nested_endpoint_id IS NULL AND tool IS NULL
                AND command_id IS NULL)
            OR (target_kind = 'endpoint_tool' AND nested_endpoint_id IS NOT NULL
                AND tool IS NOT NULL AND instance_id IS NULL AND api_call_id IS NULL
                AND script_id IS NULL AND command_id IS NULL)
            OR (target_kind = 'command' AND command_id IS NOT NULL AND instance_id IS NULL
                AND api_call_id IS NULL AND script_id IS NULL AND nested_endpoint_id IS NULL
                AND tool IS NULL))",
    "DROP INDEX ux_endpoint_aliases_endpoint_target",
    "CREATE UNIQUE INDEX ux_endpoint_aliases_endpoint_target
        ON endpoint_aliases (endpoint_id, instance_id, api_call_id, script_id, nested_endpoint_id,
            tool, command_id)
        NULLS NOT DISTINCT",
    "ALTER TABLE runs
        ADD COLUMN exec jsonb NULL,
        DROP CONSTRAINT runs_target_kind_check,
        ADD CONSTRAINT runs_target_kind_check
            CHECK (target_kind IN ('api_call', 'script', 'endpoint', 'command')),
        DROP CONSTRAINT ck_runs_endpoint,
        ADD CONSTRAINT ck_runs_endpoint
            CHECK (endpoint_slug IS NOT NULL OR target_kind IN ('script', 'command'))",
    "ALTER TABLE versions
        DROP CONSTRAINT versions_kind_check,
        ADD CONSTRAINT versions_kind_check CHECK (kind IN ('external_app', 'authorization',
            'service', 'instance', 'command', 'script', 'endpoint'))",
];

const DOWN: &[&str] = &[
    "ALTER TABLE versions
        DROP CONSTRAINT versions_kind_check,
        ADD CONSTRAINT versions_kind_check CHECK (kind IN ('external_app', 'authorization',
            'service', 'instance', 'script', 'endpoint'))",
    "ALTER TABLE runs
        DROP COLUMN exec,
        DROP CONSTRAINT runs_target_kind_check,
        ADD CONSTRAINT runs_target_kind_check
            CHECK (target_kind IN ('api_call', 'script', 'endpoint')),
        DROP CONSTRAINT ck_runs_endpoint,
        ADD CONSTRAINT ck_runs_endpoint CHECK (endpoint_slug IS NOT NULL OR target_kind = 'script')",
    "DROP INDEX ux_endpoint_aliases_endpoint_target",
    "ALTER TABLE endpoint_aliases
        DROP COLUMN command_id,
        DROP CONSTRAINT endpoint_aliases_target_kind_check,
        ADD CONSTRAINT endpoint_aliases_target_kind_check
            CHECK (target_kind IN ('method', 'script', 'endpoint_tool')),
        ADD CONSTRAINT ck_endpoint_aliases_target CHECK (
            (target_kind = 'method' AND instance_id IS NOT NULL AND api_call_id IS NOT NULL
                AND script_id IS NULL AND nested_endpoint_id IS NULL AND tool IS NULL)
            OR (target_kind = 'script' AND script_id IS NOT NULL AND instance_id IS NULL
                AND api_call_id IS NULL AND nested_endpoint_id IS NULL AND tool IS NULL)
            OR (target_kind = 'endpoint_tool' AND nested_endpoint_id IS NOT NULL
                AND tool IS NOT NULL AND instance_id IS NULL AND api_call_id IS NULL
                AND script_id IS NULL))",
    "CREATE UNIQUE INDEX ux_endpoint_aliases_endpoint_target
        ON endpoint_aliases (endpoint_id, instance_id, api_call_id, script_id, nested_endpoint_id, tool)
        NULLS NOT DISTINCT",
    "ALTER TABLE endpoint_items
        DROP COLUMN command_id,
        ADD CONSTRAINT ck_endpoint_items_target CHECK (
            (kind = 'instance' AND instance_id IS NOT NULL AND script_id IS NULL
                AND nested_endpoint_id IS NULL)
            OR (kind = 'script' AND script_id IS NOT NULL AND instance_id IS NULL
                AND nested_endpoint_id IS NULL)
            OR (kind = 'endpoint' AND nested_endpoint_id IS NOT NULL AND instance_id IS NULL
                AND script_id IS NULL))",
    "DROP TABLE script_commands",
    "DROP TABLE command_env_from",
    "DROP TABLE command_params",
    "DROP TABLE commands",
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
