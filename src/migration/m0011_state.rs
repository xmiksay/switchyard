//! m0011 — `state_entries`, the script state store (design §5, *Stav*; roadmap Fáze 1).
//!
//! Partitioned by `owner_id` until Fáze 2 introduces spaces (it recreates the database with a
//! scope column then). The primary key is the full address `(owner_id, namespace, key)`.
//! `mode` decides which of `value` (readable JSON) or `hash` (argon2id PHC string, write and
//! compare only) is set — a `CHECK` keeps exactly one of them populated. Every write takes its
//! `version` from the global `state_entry_version` sequence rather than incrementing the row's
//! own, so a version never repeats for an address — not after a revival, a `state_delete` or a
//! purge — and a stale `expected_version` can never match a recreated entry. Expired rows are
//! invisible to reads and removed by the retention sweep; the partial index serves that sweep.
//!
//! Raw SQL: a composite primary key, a cross-column `CHECK` and a partial index are clearer here
//! than through the schema builder.

use sea_orm_migration::prelude::*;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0011_state"
    }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let conn = manager.get_connection();
        conn.execute_unprepared("CREATE SEQUENCE state_entry_version AS bigint")
            .await?;
        conn.execute_unprepared(
            "CREATE TABLE state_entries (
                owner_id   uuid        NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                namespace  text        NOT NULL,
                key        text        NOT NULL,
                mode       text        NOT NULL CHECK (mode IN ('value', 'hash')),
                value      jsonb       NULL,
                hash       text        NULL,
                version    bigint      NOT NULL CHECK (version > 0),
                expires_at timestamptz NULL,
                created_at timestamptz NOT NULL DEFAULT now(),
                updated_at timestamptz NOT NULL DEFAULT now(),
                PRIMARY KEY (owner_id, namespace, key),
                CHECK ((mode = 'value' AND value IS NOT NULL AND hash IS NULL)
                    OR (mode = 'hash' AND hash IS NOT NULL AND value IS NULL))
            )",
        )
        .await?;
        conn.execute_unprepared(
            "CREATE INDEX ix_state_entries_expires_at ON state_entries (expires_at) \
             WHERE expires_at IS NOT NULL",
        )
        .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "DROP TABLE IF EXISTS state_entries; DROP SEQUENCE IF EXISTS state_entry_version",
            )
            .await?;
        Ok(())
    }
}
