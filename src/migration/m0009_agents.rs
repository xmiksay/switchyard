//! m0009 — agents, skills, setup and results (roadmap Fáze 7).
//!
//! **Commands** gain `setup` (steps run in the workspace before the script), the mandatory
//! `output_schema` (JSON Schema of `$SY_RESULT`; `{}` for every command before it) and `state`
//! (declared read/write keys). **`command_setup_instances`** records the instances a command's
//! setup uses — only for `RESTRICT`; the steps themselves are the `setup` jsonb.
//! **`run_events.stream`** gains `agent` (an agent CLI's stream-json lines).
//!
//! **`skills`** (a shared, versioned `SKILL.md` + files; an endpoint lists one as an item, kind
//! `skill`, to offer it as an MCP prompt) and **`agents`** (a oneshot Claude Code package: its
//! whole definition in `spec`, Rozhodnutí 7) with their references kept for `RESTRICT` only:
//! `agent_skills`, `agent_endpoints`, `agent_setup_instances`; **`script_agents`** is a script's
//! `agent()` manifest. **`runs`** gain `cost_usd` (the CLI's `total_cost_usd`), `agent_slug` (an
//! agent run and every run under it, for `agent.<slug>.read`), `agent_owner_id` (a personal agent's
//! owner, carried down its run tree the same way, so its owner reads a space child run and a claim
//! never reaches a personal agent) and `run_token_hash` (sha256 of the
//! agent's `sy_run_…` token, cleared when the run ends); `target_kind` `agent`, `caller_kind`
//! `run_token`.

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
    "CREATE TABLE skills (
        id               uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
        scope_kind       text        NOT NULL CHECK (scope_kind IN ('space', 'user')),
        owner_id         uuid        NULL REFERENCES users(id) ON DELETE CASCADE,
        slug             text        NOT NULL,
        version_id       uuid        NULL REFERENCES versions(id) ON DELETE RESTRICT,
        spec             jsonb       NOT NULL,
        source_plugin_id uuid        NULL REFERENCES plugins(id) ON DELETE RESTRICT,
        created_at       timestamptz NOT NULL DEFAULT now(),
        updated_at       timestamptz NOT NULL DEFAULT now(),
        CONSTRAINT ck_skills_scope CHECK ((scope_kind = 'space') = (owner_id IS NULL)),
        CONSTRAINT ck_skills_version CHECK ((scope_kind = 'user') = (version_id IS NULL)),
        CONSTRAINT ck_skills_spec CHECK (jsonb_typeof(spec) = 'object')
    )",
    "CREATE UNIQUE INDEX ux_skills_slug ON skills (slug)",
    "CREATE TABLE agents (
        id               uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
        scope_kind       text        NOT NULL CHECK (scope_kind IN ('space', 'user')),
        owner_id         uuid        NULL REFERENCES users(id) ON DELETE CASCADE,
        slug             text        NOT NULL,
        version_id       uuid        NULL REFERENCES versions(id) ON DELETE RESTRICT,
        spec             jsonb       NOT NULL,
        source_plugin_id uuid        NULL REFERENCES plugins(id) ON DELETE RESTRICT,
        created_at       timestamptz NOT NULL DEFAULT now(),
        updated_at       timestamptz NOT NULL DEFAULT now(),
        CONSTRAINT ck_agents_scope CHECK ((scope_kind = 'space') = (owner_id IS NULL)),
        CONSTRAINT ck_agents_version CHECK ((scope_kind = 'user') = (version_id IS NULL)),
        CONSTRAINT ck_agents_spec CHECK (jsonb_typeof(spec) = 'object')
    )",
    "CREATE UNIQUE INDEX ux_agents_slug ON agents (slug)",
    "CREATE TABLE agent_skills (
        agent_id uuid NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
        skill_id uuid NOT NULL REFERENCES skills(id) ON DELETE RESTRICT,
        PRIMARY KEY (agent_id, skill_id)
    )",
    "CREATE TABLE agent_endpoints (
        agent_id    uuid NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
        endpoint_id uuid NOT NULL REFERENCES endpoints(id) ON DELETE RESTRICT,
        PRIMARY KEY (agent_id, endpoint_id)
    )",
    "CREATE TABLE agent_setup_instances (
        agent_id    uuid NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
        instance_id uuid NOT NULL REFERENCES instances(id) ON DELETE RESTRICT,
        PRIMARY KEY (agent_id, instance_id)
    )",
    "CREATE TABLE script_agents (
        script_id uuid NOT NULL REFERENCES scripts(id) ON DELETE CASCADE,
        agent_id  uuid NOT NULL REFERENCES agents(id) ON DELETE RESTRICT,
        PRIMARY KEY (script_id, agent_id)
    )",
    "ALTER TABLE endpoint_items
        ADD COLUMN skill_id uuid NULL REFERENCES skills(id) ON DELETE RESTRICT,
        DROP CONSTRAINT endpoint_items_kind_check,
        ADD CONSTRAINT endpoint_items_kind_check
            CHECK (kind IN ('instance', 'script', 'endpoint', 'command', 'skill')),
        DROP CONSTRAINT ck_endpoint_items_target,
        ADD CONSTRAINT ck_endpoint_items_target CHECK (
            (kind = 'instance' AND instance_id IS NOT NULL AND script_id IS NULL
                AND nested_endpoint_id IS NULL AND command_id IS NULL AND skill_id IS NULL)
            OR (kind = 'script' AND script_id IS NOT NULL AND instance_id IS NULL
                AND nested_endpoint_id IS NULL AND command_id IS NULL AND skill_id IS NULL)
            OR (kind = 'endpoint' AND nested_endpoint_id IS NOT NULL AND instance_id IS NULL
                AND script_id IS NULL AND command_id IS NULL AND skill_id IS NULL)
            OR (kind = 'command' AND command_id IS NOT NULL AND instance_id IS NULL
                AND script_id IS NULL AND nested_endpoint_id IS NULL AND skill_id IS NULL)
            OR (kind = 'skill' AND skill_id IS NOT NULL AND instance_id IS NULL
                AND script_id IS NULL AND nested_endpoint_id IS NULL AND command_id IS NULL))",
    "CREATE UNIQUE INDEX ux_endpoint_items_skill ON endpoint_items (endpoint_id, skill_id)",
    "ALTER TABLE runs
        ADD COLUMN cost_usd numeric(12, 6) NULL,
        ADD COLUMN agent_slug text NULL,
        ADD COLUMN agent_owner_id uuid NULL,
        ADD COLUMN run_token_hash text NULL,
        DROP CONSTRAINT runs_target_kind_check,
        ADD CONSTRAINT runs_target_kind_check
            CHECK (target_kind IN ('api_call', 'script', 'endpoint', 'command', 'agent')),
        DROP CONSTRAINT ck_runs_endpoint,
        ADD CONSTRAINT ck_runs_endpoint
            CHECK (endpoint_slug IS NOT NULL OR target_kind IN ('script', 'command', 'agent')),
        DROP CONSTRAINT runs_caller_kind_check,
        ADD CONSTRAINT runs_caller_kind_check
            CHECK (caller_kind IN ('session', 'oauth', 'idp_token', 'service_token', 'cli',
                'hook', 'schedule', 'run_token'))",
    "CREATE UNIQUE INDEX ux_runs_run_token ON runs (run_token_hash) WHERE run_token_hash IS NOT NULL",
    "CREATE INDEX ix_runs_agent_cost ON runs (target_slug, created_at) WHERE target_kind = 'agent'",
    "ALTER TABLE versions
        DROP CONSTRAINT versions_kind_check,
        ADD CONSTRAINT versions_kind_check CHECK (kind IN ('external_app', 'authorization',
            'service', 'instance', 'command', 'script', 'endpoint', 'skill', 'agent'))",
];

const DOWN: &[&str] = &[
    "ALTER TABLE versions
        DROP CONSTRAINT versions_kind_check,
        ADD CONSTRAINT versions_kind_check CHECK (kind IN ('external_app', 'authorization',
            'service', 'instance', 'command', 'script', 'endpoint'))",
    "DROP INDEX ix_runs_agent_cost",
    "DROP INDEX ux_runs_run_token",
    "ALTER TABLE runs DROP COLUMN cost_usd, DROP COLUMN agent_slug, DROP COLUMN agent_owner_id, \
        DROP COLUMN run_token_hash",
    "DROP INDEX ux_endpoint_items_skill",
    "ALTER TABLE endpoint_items DROP COLUMN skill_id",
    "DROP TABLE script_agents",
    "DROP TABLE agent_setup_instances",
    "DROP TABLE agent_endpoints",
    "DROP TABLE agent_skills",
    "DROP TABLE agents",
    "DROP TABLE skills",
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
