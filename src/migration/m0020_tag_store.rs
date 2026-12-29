//! m0020 — the tag store (issue #53). A tag becomes an object of its own (`slug`, `name`,
//! `description`, `color`), managed by `admin` and not versioned; an object carries tags through
//! `object_tags (kind, object_key, tag_id)` — its slug, or a runner's / token's id — outside its
//! definition, its versions and packs.
//!
//! Every existing tag keeps its row (the old `name` becomes the `slug`, `name` = the slug, no
//! description, the default colour) and every `api_call_tags` / `script_tags` membership becomes
//! an `object_tags` row; the two joins are dropped.
//!
//! **`versions.content` is left as it was.** An api_call's or script's content may still hold a
//! `tags` array; the hash covers the stored content (`versioning::heads::recompute_one`), so
//! rewriting it would break every such approved version's hash (m0017's caveat). The content
//! types no longer have the field, so it is ignored on read and gone from the next version.
//!
//! **A deleted object forgets its tags:** a row trigger on each taggable table deletes the
//! object's `object_tags`, whatever deletes the row (a store, an approval's tombstone, a cascade,
//! a plugin uninstall) — so a slug used again later starts untagged. Deleting a tag cascades to
//! its assignments.

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0020_tag_store"
    }
}

/// `(table, kind, key column)` of every taggable table.
const TAGGABLE: &[(&str, &str, &str)] = &[
    ("services", "service", "slug"),
    ("api_calls", "api_call", "slug"),
    ("instances", "instance", "slug"),
    ("authorizations", "authorization", "slug"),
    ("external_apps", "external_app", "slug"),
    ("scripts", "script", "slug"),
    ("commands", "command", "slug"),
    ("agents", "agent", "slug"),
    ("skills", "skill", "slug"),
    ("endpoints", "endpoint", "slug"),
    ("hooks", "hook", "slug"),
    ("schedules", "schedule", "slug"),
    ("runners", "runner", "id"),
    ("service_tokens", "token", "id"),
];

const UP: &[&str] = &[
    "ALTER TABLE tags RENAME COLUMN name TO slug",
    "ALTER INDEX ux_tags_name RENAME TO ux_tags_slug",
    "ALTER TABLE tags
        ADD COLUMN name        text        NULL,
        ADD COLUMN description text        NOT NULL DEFAULT '',
        ADD COLUMN color       text        NULL,
        ADD COLUMN updated_at  timestamptz NOT NULL DEFAULT now(),
        ADD CONSTRAINT ck_tags_color CHECK (color IS NULL OR color ~ '^#[0-9a-f]{6}$')",
    "UPDATE tags SET name = slug",
    "ALTER TABLE tags ALTER COLUMN name SET NOT NULL",
    "CREATE TABLE object_tags (
        kind       text NOT NULL CHECK (kind IN ('service', 'api_call', 'instance',
                       'authorization', 'external_app', 'script', 'command', 'agent', 'skill',
                       'endpoint', 'hook', 'schedule', 'runner', 'token')),
        object_key text NOT NULL,
        tag_id     uuid NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
        PRIMARY KEY (kind, object_key, tag_id)
    )",
    "CREATE INDEX ix_object_tags_tag ON object_tags (tag_id)",
    "INSERT INTO object_tags (kind, object_key, tag_id)
        SELECT 'api_call', a.slug, t.tag_id FROM api_call_tags t JOIN api_calls a ON a.id = t.api_call_id",
    "INSERT INTO object_tags (kind, object_key, tag_id)
        SELECT 'script', s.slug, t.tag_id FROM script_tags t JOIN scripts s ON s.id = t.script_id",
    "DROP TABLE api_call_tags",
    "DROP TABLE script_tags",
    "CREATE FUNCTION sy_forget_tags_by_slug() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN
            DELETE FROM object_tags WHERE kind = TG_ARGV[0] AND object_key = OLD.slug;
            RETURN OLD;
        END $$",
    "CREATE FUNCTION sy_forget_tags_by_id() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN
            DELETE FROM object_tags WHERE kind = TG_ARGV[0] AND object_key = OLD.id::text;
            RETURN OLD;
        END $$",
];

const DOWN: &[&str] = &[
    "DROP FUNCTION sy_forget_tags_by_slug() CASCADE",
    "DROP FUNCTION sy_forget_tags_by_id() CASCADE",
    "CREATE TABLE api_call_tags (
        api_call_id uuid NOT NULL REFERENCES api_calls(id) ON DELETE CASCADE,
        tag_id      uuid NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
        PRIMARY KEY (api_call_id, tag_id)
    )",
    "CREATE TABLE script_tags (
        script_id uuid NOT NULL REFERENCES scripts(id) ON DELETE CASCADE,
        tag_id    uuid NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
        PRIMARY KEY (script_id, tag_id)
    )",
    "INSERT INTO api_call_tags (api_call_id, tag_id)
        SELECT a.id, o.tag_id FROM object_tags o JOIN api_calls a ON a.slug = o.object_key
        WHERE o.kind = 'api_call'",
    "INSERT INTO script_tags (script_id, tag_id)
        SELECT s.id, o.tag_id FROM object_tags o JOIN scripts s ON s.slug = o.object_key
        WHERE o.kind = 'script'",
    "DROP TABLE object_tags",
    "ALTER TABLE tags DROP CONSTRAINT ck_tags_color,
        DROP COLUMN name, DROP COLUMN description, DROP COLUMN color, DROP COLUMN updated_at",
    "ALTER INDEX ux_tags_slug RENAME TO ux_tags_name",
    "ALTER TABLE tags RENAME COLUMN slug TO name",
];

fn trigger_statements() -> Vec<String> {
    TAGGABLE
        .iter()
        .map(|(table, kind, key)| {
            format!(
                "CREATE TRIGGER tg_{table}_forget_tags AFTER DELETE ON {table} FOR EACH ROW \
                 EXECUTE FUNCTION sy_forget_tags_by_{key}('{kind}')"
            )
        })
        .collect()
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, UP).await?;
        let triggers = trigger_statements();
        let refs: Vec<&str> = triggers.iter().map(String::as_str).collect();
        run_all(manager, &refs).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, DOWN).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_taggable_kind_has_a_forget_trigger() {
        let kinds: Vec<&str> = TAGGABLE.iter().map(|(_, k, _)| *k).collect();
        let all: Vec<&str> = crate::model::TagKind::ALL
            .iter()
            .map(|k| k.as_str())
            .collect();
        assert_eq!(kinds, all);
        for (_, kind, key) in TAGGABLE {
            let by_id = crate::model::TagKind::ALL
                .iter()
                .any(|k| k.as_str() == *kind && k.keyed_by_id());
            assert_eq!(*key == "id", by_id, "{kind}");
        }
    }
}
