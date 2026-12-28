//! m0017 — a command or agent names its secrets as scope variables (`vars`, roadmap Fáze 12)
//! instead of `env_from` instances.
//!
//! **`commands.vars`** is a JSON array of variable names (versioned with the command; the values
//! live in `scope_vars`, m0016). **`command_env_from`** is dropped, and every `env_from` of a
//! command's or an agent's `run` setup step — live rows and versions alike — is removed (switchyard
//! was not in production; such a step simply runs without that variable until its definition
//! names a scope variable instead). Going back restores the empty table and column
//! shapes, not the removed references.
//!
//! **`versions.hash` and `version_pins` are left as they were.** A rewritten version's stored hash
//! no longer matches its content (and its pins may still name an instance only `env_from`
//! referenced), so the next change set touching a neighbouring object gives that approved command
//! or agent a spurious re-pinned pending version (`versioning::heads::recompute_one`). A database
//! that held a command or agent version with `env_from` needs `make db-reset` (or that pending
//! version re-approved) after this migration — `docs/operations.md` §1; a fresh database is not
//! affected.

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0017_vars_replace_env_from"
    }
}

const UP: &[&str] = &[
    "ALTER TABLE commands
        ADD COLUMN vars jsonb NOT NULL DEFAULT '[]',
        ADD CONSTRAINT ck_commands_vars CHECK (jsonb_typeof(vars) = 'array')",
    "DROP TABLE command_env_from",
    "CREATE FUNCTION sy_m0017_strip(steps jsonb) RETURNS jsonb LANGUAGE sql IMMUTABLE AS $$
        SELECT coalesce(
            jsonb_agg(CASE WHEN jsonb_typeof(s->'run') = 'object'
                           THEN jsonb_set(s, '{run}', (s->'run') - 'env_from')
                           ELSE s END
                      ORDER BY i),
            '[]'::jsonb)
        FROM jsonb_array_elements(steps) WITH ORDINALITY AS t(s, i)
    $$",
    "UPDATE commands SET setup = sy_m0017_strip(setup) WHERE setup::text LIKE '%\"env_from\"%'",
    "UPDATE agents SET spec = jsonb_set(spec, '{setup}', sy_m0017_strip(spec->'setup'))
        WHERE jsonb_typeof(spec->'setup') = 'array' AND (spec->'setup')::text LIKE '%\"env_from\"%'",
    "UPDATE versions SET content = jsonb_set(content, '{setup}', sy_m0017_strip(content->'setup'))
        WHERE kind IN ('command', 'agent') AND jsonb_typeof(content->'setup') = 'array'
          AND (content->'setup')::text LIKE '%\"env_from\"%'",
    "UPDATE versions SET content = content - 'env_from'
        WHERE kind = 'command' AND content ? 'env_from'",
    "DROP FUNCTION sy_m0017_strip(jsonb)",
];

const DOWN: &[&str] = &[
    "CREATE TABLE command_env_from (
        command_id  uuid NOT NULL REFERENCES commands(id) ON DELETE CASCADE,
        var         text NOT NULL,
        instance_id uuid NOT NULL REFERENCES instances(id) ON DELETE RESTRICT,
        PRIMARY KEY (command_id, var)
    )",
    "ALTER TABLE commands DROP COLUMN vars",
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
