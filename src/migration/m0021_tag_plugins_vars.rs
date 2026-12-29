//! m0021 — plugins and scope variables carry tags too (issue #53: everything with a list can be
//! tagged). Two more `object_tags.kind` values and their forget triggers, on top of m0020:
//!
//! - `plugin`: keyed by the plugin's name (`plugins.slug`); uninstalling it (its row goes)
//!   forgets its tags.
//! - `var`: keyed `space:NAME` for a space variable and `user:<owner uuid>:NAME` for a personal
//!   one (`model::var_key`) — a name is unique only within its scope. Deleting the variable,
//!   or its owner, forgets its tags.

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0021_tag_plugins_vars"
    }
}

/// `(table, kind, trigger function)` of every table this migration makes taggable.
pub(super) const TAGGABLE: &[(&str, &str, &str)] = &[
    ("plugins", "plugin", "sy_forget_tags_by_slug('plugin')"),
    ("scope_vars", "var", "sy_forget_tags_of_var()"),
];

const UP: &[&str] = &[
    "ALTER TABLE object_tags DROP CONSTRAINT object_tags_kind_check",
    "ALTER TABLE object_tags ADD CONSTRAINT object_tags_kind_check CHECK (kind IN ('service',
        'api_call', 'instance', 'authorization', 'external_app', 'script', 'command', 'agent',
        'skill', 'endpoint', 'hook', 'schedule', 'runner', 'token', 'plugin', 'var'))",
    "CREATE FUNCTION sy_forget_tags_of_var() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN
            DELETE FROM object_tags WHERE kind = 'var' AND object_key = CASE
                WHEN OLD.owner_id IS NULL THEN 'space:' || OLD.name
                ELSE 'user:' || OLD.owner_id::text || ':' || OLD.name END;
            RETURN OLD;
        END $$",
];

const DOWN: &[&str] = &[
    "DROP TRIGGER tg_plugins_forget_tags ON plugins",
    "DROP TRIGGER tg_scope_vars_forget_tags ON scope_vars",
    "DROP FUNCTION sy_forget_tags_of_var()",
    "DELETE FROM object_tags WHERE kind IN ('plugin', 'var')",
    "ALTER TABLE object_tags DROP CONSTRAINT object_tags_kind_check",
    "ALTER TABLE object_tags ADD CONSTRAINT object_tags_kind_check CHECK (kind IN ('service',
        'api_call', 'instance', 'authorization', 'external_app', 'script', 'command', 'agent',
        'skill', 'endpoint', 'hook', 'schedule', 'runner', 'token'))",
];

fn trigger_statements() -> Vec<String> {
    TAGGABLE
        .iter()
        .map(|(table, _, function)| {
            format!(
                "CREATE TRIGGER tg_{table}_forget_tags AFTER DELETE ON {table} FOR EACH ROW \
                 EXECUTE FUNCTION {function}"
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
    use crate::model::TagKind;

    /// m0020's triggers and this migration's cover every taggable kind, each once.
    #[test]
    fn every_taggable_kind_has_a_forget_trigger() {
        let kinds: Vec<&str> = super::super::m0020_tag_store::TAGGABLE
            .iter()
            .map(|(_, k, _)| *k)
            .chain(TAGGABLE.iter().map(|(_, k, _)| *k))
            .collect();
        let all: Vec<&str> = TagKind::ALL.iter().map(|k| k.as_str()).collect();
        assert_eq!(kinds, all);
        for (_, kind, _) in TAGGABLE {
            let quoted = format!("'{kind}'");
            assert!(UP[1].contains(&quoted), "{kind}");
            assert!(!DOWN[DOWN.len() - 1].contains(&quoted), "{kind}");
        }
    }
}
