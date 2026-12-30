//! m0024 — the audit of human writes to script state (issue #81): `/api/state` and the control
//! plane's `state.set` / `state.delete` let a person set, delete or re-time an entry, and every
//! such change is a row here — who, when, which partition, namespace, key and what — **never the
//! value** (a `hash` entry's plaintext must not land anywhere). Append-only: nothing updates a
//! row; the retention sweep deletes rows older than `SY_RETENTION_DAYS`.
//!
//! No foreign keys, on purpose: the record outlives the user (`actor_id`, `owner_id`) and the
//! draft layer's pending version (`layer`) it names. A script's own writes are not logged here —
//! its run is its audit (`runs`).

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0024_state_changes"
    }
}

const UP: &[&str] = &[
    "CREATE TABLE state_changes (
        id         bigint      GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
        at         timestamptz NOT NULL DEFAULT now(),
        actor_id   uuid        NULL,
        scope_kind text        NOT NULL CHECK (scope_kind IN ('space', 'user')),
        owner_id   uuid        NULL,
        layer      uuid        NULL,
        namespace  text        NOT NULL,
        key        text        NOT NULL,
        op         text        NOT NULL CHECK (op IN ('set', 'delete', 'ttl')),
        mode       text        NULL CHECK (mode IN ('value', 'hash')),
        version    bigint      NULL
    )",
    "CREATE INDEX ix_state_changes_at ON state_changes (at)",
];

const DOWN: &[&str] = &["DROP TABLE state_changes"];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, UP).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, DOWN).await
    }
}
