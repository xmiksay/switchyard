//! m0026 — a draft's state layer dies with its version's decision and with its author (#85);
//! before that fix, decided drafts and drafts of deleted users left their layers' rows behind.
//! This deletes them once: every layer whose version is no longer pending, and the layer of an
//! authorless pending version that a draft run wrote to (`runs.state_layer`), unless a person who
//! still exists edited that layer over `/api/state` (a `state_changes` row) after its last draft
//! run started — the deleted author's own edits keep nothing (`actor_id` has no foreign key, so
//! their rows still name them).
//!
//! An authorless pending version is also what a CLI proposal (`make seed`, `import --space`, a
//! plugin apply) leaves, and its layer is legitimate — an `admin` reads and writes it over
//! `/api/state`. Only a draft run tells a deleted author's draft apart: a draft runs for its
//! author only (`authz::can_run_draft`), so an authorless version never had one of its own. But
//! an author's draft a CLI proposal took over later is authorless too, with its old draft runs;
//! the takeover emptied the layer (`VersionStore::update_pending`), so whatever it holds was an
//! admin's edit since — the audit row after the last run keeps it.
//!
//! What stays: a deleted author's layer written only over `/api/state`, or whose draft runs the
//! retention sweep already removed, or that an admin edited after its last draft run (the deleted
//! author's entries then stay beside the admin's). All of it goes with the draft's decision.
//!
//! A data cleanup with nothing to restore — `down` is a no-op.

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0026_orphan_state_layers"
    }
}

const UP: &[&str] = &["DELETE FROM state_entries WHERE layer IN \
     (SELECT v.id FROM versions v WHERE v.status <> 'pending' \
        OR (v.author_id IS NULL \
            AND EXISTS (SELECT 1 FROM runs r WHERE r.state_layer = v.id) \
            AND NOT EXISTS (SELECT 1 FROM state_changes c WHERE c.layer = v.id \
                AND EXISTS (SELECT 1 FROM users u WHERE u.id = c.actor_id) \
                AND c.at > (SELECT max(r2.created_at) FROM runs r2 \
                            WHERE r2.state_layer = v.id))))"];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, UP).await
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Ok(())
    }
}
