//! m0016 — scope variables (roadmap Fáze 12): a secret `NAME = value` of the space or of one
//! user's personal space, like a CI/CD variable. Not versioned (the space's are `admin`'s and
//! change at once, a personal one is its owner's). `value` is sealed (AAD
//! `scope_vars\0value\0<id>`); a command or agent names the ones its process receives in `vars`.

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0016_scope_vars"
    }
}

const UP: &[&str] = &[
    "CREATE TABLE scope_vars (
        id          uuid        PRIMARY KEY,
        scope_kind  text        NOT NULL CHECK (scope_kind IN ('space', 'user')),
        owner_id    uuid        NULL REFERENCES users(id) ON DELETE CASCADE,
        name        text        NOT NULL CHECK (name ~ '^[A-Z_][A-Z0-9_]*$'),
        value       jsonb       NOT NULL,
        updated_by  uuid        NULL REFERENCES users(id) ON DELETE SET NULL,
        created_at  timestamptz NOT NULL DEFAULT now(),
        updated_at  timestamptz NOT NULL DEFAULT now(),
        CONSTRAINT ck_scope_vars_scope CHECK ((scope_kind = 'space') = (owner_id IS NULL))
    )",
    "CREATE UNIQUE INDEX ux_scope_vars_name ON scope_vars (owner_id, name) NULLS NOT DISTINCT",
    "COMMENT ON COLUMN scope_vars.value IS 'sealed'",
];

const DOWN: &[&str] = &["DROP TABLE scope_vars"];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, UP).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, DOWN).await
    }
}
