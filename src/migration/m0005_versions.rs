//! m0005 — versions of space objects, their pins and the audited change sets (roadmap 2c, I8).
//!
//! **Live tables hold only the approved state** (R2c/T1). A space object's every change is a
//! `versions` row (`content` is its canonical JSON, never a secret); at most one `pending` version
//! per object (`ux_versions_pending`). Approving a change set materializes its versions into the
//! live tables in one transaction and stamps each row with its `version_id`; `CHECK ((scope_kind =
//! 'user') = (version_id IS NULL))` makes that the only writer of a space row. Personal objects
//! have no versions.
//!
//! `version_pins` records which version of each dependency a version was made against (the hash
//! covers them). `change_sets` audits every decision (approve / reject / discard); a version gets
//! its `change_set_id` when the decision closes it. `applied_directly` marks a set its author
//! proposed and approved at once ("save and approve", Fáze H, only without four eyes).
//!
//! `versions.sealed` holds the credential or client secret of an object that has no approved
//! version yet (AAD `versions\0sealed\0<id>`), re-sealed into the live row on approval;
//! `versions.expires_at` likewise carries a new token authorization's expiry. An approved
//! object's secret and expiry live in its row and change at once (R2c/T7).
//!
//! `versions.source_plugin_id` (Fáze 5) is a version's provenance: outside the hash, inherited by
//! every later version of the object, copied to the live row on materialization. `SET NULL`, so
//! history never keeps an uninstalled plugin's row alive.
//!
//! `runs` record whether they ran a draft and the version ids they ran on; `state_entries.layer`
//! is the draft layer of a pending version (design §5): a draft run reads through to the live
//! state and writes (or tombstones) only in its layer, which dies with the version's decision.

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0005_versions"
    }
}

const LIVE: &[&str] = &[
    "services",
    "api_calls",
    "external_apps",
    "authorizations",
    "instances",
    "scripts",
    "endpoints",
];

const UP: &[&str] = &[
    "CREATE TABLE change_sets (
        id         uuid        PRIMARY KEY,
        decision   text        NOT NULL CHECK (decision IN ('approved', 'rejected', 'discarded')),
        set_hash   text        NOT NULL,
        decided_by uuid        NULL REFERENCES users(id) ON DELETE SET NULL,
        decided_at timestamptz NOT NULL DEFAULT now(),
        four_eyes  boolean     NOT NULL,
        applied_directly boolean NOT NULL DEFAULT false
    )",
    "CREATE TABLE versions (
        id            uuid        PRIMARY KEY,
        object_id     uuid        NOT NULL,
        kind          text        NOT NULL CHECK (kind IN ('external_app', 'authorization',
                                      'service', 'instance', 'script', 'endpoint')),
        slug          text        NOT NULL,
        status        text        NOT NULL CHECK (status IN ('pending', 'approved', 'superseded',
                                      'rejected', 'discarded')),
        deleted       boolean     NOT NULL DEFAULT false,
        content       jsonb       NOT NULL,
        hash          text        NOT NULL,
        sealed        jsonb       NULL,
        expires_at    timestamptz NULL,
        author_id     uuid        NULL REFERENCES users(id) ON DELETE SET NULL,
        change_set_id uuid        NULL REFERENCES change_sets(id) ON DELETE RESTRICT,
        source_plugin_id uuid     NULL REFERENCES plugins(id) ON DELETE SET NULL,
        created_at    timestamptz NOT NULL DEFAULT now(),
        updated_at    timestamptz NOT NULL DEFAULT now(),
        CONSTRAINT ck_versions_open CHECK ((status = 'pending') = (change_set_id IS NULL))
    )",
    "CREATE UNIQUE INDEX ux_versions_pending ON versions (object_id) WHERE status = 'pending'",
    "CREATE UNIQUE INDEX ux_versions_approved ON versions (object_id) WHERE status = 'approved'",
    "CREATE UNIQUE INDEX ux_versions_pending_slug ON versions (kind, slug) WHERE status = 'pending'",
    "CREATE INDEX ix_versions_kind_slug ON versions (kind, slug)",
    "CREATE INDEX ix_versions_plugin ON versions (source_plugin_id)
        WHERE source_plugin_id IS NOT NULL",
    "COMMENT ON COLUMN versions.sealed IS 'sealed'",
    "CREATE TABLE version_pins (
        version_id     uuid NOT NULL REFERENCES versions(id) ON DELETE CASCADE,
        dep_object_id  uuid NOT NULL,
        dep_version_id uuid NOT NULL REFERENCES versions(id) ON DELETE RESTRICT,
        PRIMARY KEY (version_id, dep_object_id)
    )",
    "CREATE INDEX ix_version_pins_dep ON version_pins (dep_object_id)",
    "ALTER TABLE runs
        ADD COLUMN draft       boolean NOT NULL DEFAULT false,
        ADD COLUMN versions    jsonb   NOT NULL DEFAULT '{}',
        ADD COLUMN state_layer uuid    NULL",
    "ALTER TABLE state_entries
        ADD COLUMN layer uuid NULL REFERENCES versions(id) ON DELETE CASCADE,
        DROP CONSTRAINT ux_state_entries_address,
        ADD CONSTRAINT ux_state_entries_address
            UNIQUE NULLS NOT DISTINCT (owner_id, layer, namespace, key),
        ADD CONSTRAINT ck_state_entries_layer CHECK (layer IS NULL OR scope_kind = 'space'),
        ADD CONSTRAINT ck_state_entries_tombstone CHECK (mode <> 'tombstone' OR layer IS NOT NULL)",
    "CREATE INDEX ix_state_entries_layer ON state_entries (layer) WHERE layer IS NOT NULL",
];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, UP).await?;
        for table in LIVE {
            let sql = format!(
                "ALTER TABLE {table}
                    ADD COLUMN version_id uuid NULL REFERENCES versions(id) ON DELETE RESTRICT,
                    ADD CONSTRAINT ck_{table}_version CHECK ((scope_kind = 'user') = (version_id IS NULL))"
            );
            run_all(manager, &[sql.as_str()]).await?;
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        for table in LIVE {
            let sql = format!("ALTER TABLE {table} DROP COLUMN version_id");
            run_all(manager, &[sql.as_str()]).await?;
        }
        run_all(
            manager,
            &[
                "DELETE FROM state_entries WHERE layer IS NOT NULL",
                "ALTER TABLE state_entries
                    DROP CONSTRAINT ux_state_entries_address,
                    DROP CONSTRAINT ck_state_entries_layer,
                    DROP CONSTRAINT ck_state_entries_tombstone,
                    DROP COLUMN layer,
                    ADD CONSTRAINT ux_state_entries_address
                        UNIQUE NULLS NOT DISTINCT (owner_id, namespace, key)",
                "ALTER TABLE runs DROP COLUMN draft, DROP COLUMN versions, DROP COLUMN state_layer",
                "DROP TABLE version_pins",
                "DROP TABLE versions",
                "DROP TABLE change_sets",
            ],
        )
        .await
    }
}
