//! `plugins` façade (roadmap Fáze 5) and the plugin provenance of live rows. Generic over
//! [`Conn`]: installing writes the plugin row, its drafts and its hooks in one transaction, and
//! an approval stamps provenance and sweeps uninstalled plugins inside its own.
//!
//! Provenance lives on versions (`versions.source_plugin_id`); the live tables' column is written
//! only here, by [`PluginStore::stamp_live`] after a version is materialized — so no definition
//! store or entity needs to know about plugins.

use std::collections::BTreeMap;

use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, QueryOrder, Set, Statement, Value,
};
use uuid::Uuid;

use crate::entity::plugins;
use crate::model::{ObjectKind, PluginRecord, PluginStatus, Slug};

use super::conn::Conn;
use super::{StoreError, db_err, json_string_map, parse_slug};

/// Every live table a plugin's objects land in (versioned kinds, `api_calls` and triggers).
const LIVE_TABLES: &[&str] = &[
    "external_apps",
    "authorizations",
    "services",
    "api_calls",
    "instances",
    "commands",
    "skills",
    "agents",
    "scripts",
    "endpoints",
    "hooks",
    "schedules",
];

pub(crate) fn live_table(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::ExternalApp => "external_apps",
        ObjectKind::Authorization => "authorizations",
        ObjectKind::Service => "services",
        ObjectKind::Instance => "instances",
        ObjectKind::Command => "commands",
        ObjectKind::Skill => "skills",
        ObjectKind::Agent => "agents",
        ObjectKind::Script => "scripts",
        ObjectKind::Endpoint => "endpoints",
    }
}

/// What a plugin row is written with.
#[derive(Debug, Clone)]
pub struct PluginWrite {
    pub version: String,
    pub manifest: String,
    pub params: BTreeMap<String, String>,
    pub updated_by: Option<Uuid>,
}

#[derive(Clone)]
pub struct PluginStore<C> {
    db: C,
}

impl<C: Conn> PluginStore<C> {
    pub fn new(db: C) -> Self {
        Self { db }
    }

    pub async fn get(&self, slug: &Slug) -> Result<Option<PluginRecord>, StoreError> {
        plugins::Entity::find()
            .filter(plugins::Column::Slug.eq(slug.as_str()))
            .filter(plugins::Column::OwnerId.is_null())
            .one(&self.db)
            .await
            .map_err(db_err("plugin::get"))?
            .map(to_model)
            .transpose()
    }

    pub async fn list(&self) -> Result<Vec<PluginRecord>, StoreError> {
        plugins::Entity::find()
            .filter(plugins::Column::OwnerId.is_null())
            .order_by_asc(plugins::Column::Slug)
            .all(&self.db)
            .await
            .map_err(db_err("plugin::list"))?
            .into_iter()
            .map(to_model)
            .collect()
    }

    /// Installs (or re-applies) the space plugin `slug`: status back to `installed`.
    pub async fn upsert(&self, slug: &Slug, w: &PluginWrite) -> Result<PluginRecord, StoreError> {
        let params = serde_json::to_value(&w.params)
            .map_err(|e| StoreError::Internal(format!("encoding plugin params: {e}")))?;
        let now = Utc::now();
        match self.get(slug).await? {
            Some(existing) => {
                plugins::ActiveModel {
                    id: Set(existing.id),
                    version: Set(w.version.clone()),
                    manifest: Set(w.manifest.clone()),
                    params: Set(params),
                    status: Set(PluginStatus::Installed.as_str().to_owned()),
                    updated_by: Set(w.updated_by),
                    updated_at: Set(now.into()),
                    ..Default::default()
                }
                .update(&self.db)
                .await
                .map_err(db_err("plugin::upsert"))?;
            }
            None => {
                plugins::ActiveModel {
                    id: Set(Uuid::new_v4()),
                    scope_kind: Set("space".to_owned()),
                    owner_id: Set(None),
                    slug: Set(slug.as_str().to_owned()),
                    version: Set(w.version.clone()),
                    manifest: Set(w.manifest.clone()),
                    params: Set(params),
                    status: Set(PluginStatus::Installed.as_str().to_owned()),
                    updated_by: Set(w.updated_by),
                    installed_at: Set(now.into()),
                    updated_at: Set(now.into()),
                }
                .insert(&self.db)
                .await
                .map_err(db_err("plugin::upsert"))?;
            }
        }
        self.get(slug).await?.ok_or(StoreError::NotFound)
    }

    pub async fn set_status(&self, id: Uuid, status: PluginStatus) -> Result<(), StoreError> {
        plugins::ActiveModel {
            id: Set(id),
            status: Set(status.as_str().to_owned()),
            updated_at: Set(Utc::now().into()),
            ..Default::default()
        }
        .update(&self.db)
        .await
        .map_err(db_err("plugin::set_status"))?;
        Ok(())
    }

    async fn exec(
        &self,
        context: &'static str,
        sql: &str,
        values: Vec<Value>,
    ) -> Result<u64, StoreError> {
        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                self.db.get_database_backend(),
                sql,
                values,
            ))
            .await
            .map_err(db_err(context))?;
        Ok(res.rows_affected())
    }

    /// Copies a materialized version's provenance to its live row (and a service's api_calls).
    pub(crate) async fn stamp_live(
        &self,
        kind: ObjectKind,
        version_id: Uuid,
        plugin: Option<Uuid>,
    ) -> Result<(), StoreError> {
        let table = live_table(kind);
        let sql = format!("UPDATE {table} SET source_plugin_id = $1 WHERE version_id = $2");
        self.exec(
            "plugin::stamp_live",
            &sql,
            vec![plugin.into(), version_id.into()],
        )
        .await?;
        if kind == ObjectKind::Service {
            self.exec(
                "plugin::stamp_live",
                "UPDATE api_calls SET source_plugin_id = $1
                 WHERE service_id IN (SELECT id FROM services WHERE version_id = $2)",
                vec![plugin.into(), version_id.into()],
            )
            .await?;
        }
        Ok(())
    }

    /// Marks hook `hook_id` as the plugin's.
    pub(crate) async fn stamp_hook(&self, hook_id: Uuid, plugin: Uuid) -> Result<(), StoreError> {
        self.exec(
            "plugin::stamp_hook",
            "UPDATE hooks SET source_plugin_id = $1 WHERE id = $2",
            vec![plugin.into(), hook_id.into()],
        )
        .await?;
        Ok(())
    }

    /// The plugin a hook belongs to: `None` for no such hook, `Some(None)` for a hook of nobody's.
    pub async fn hook_owner(&self, slug: &Slug) -> Result<Option<Option<Uuid>>, StoreError> {
        let row = self
            .db
            .query_one(Statement::from_sql_and_values(
                self.db.get_database_backend(),
                "SELECT source_plugin_id FROM hooks WHERE slug = $1",
                [slug.as_str().into()],
            ))
            .await
            .map_err(db_err("plugin::hook_owner"))?;
        row.map(|r| r.try_get::<Option<Uuid>>("", "source_plugin_id"))
            .transpose()
            .map_err(db_err("plugin::hook_owner"))
    }

    /// The slugs of the plugin's hooks.
    pub async fn hooks_of(&self, plugin: Uuid) -> Result<Vec<Slug>, StoreError> {
        let rows = self
            .db
            .query_all(Statement::from_sql_and_values(
                self.db.get_database_backend(),
                "SELECT slug FROM hooks WHERE source_plugin_id = $1 ORDER BY slug",
                [plugin.into()],
            ))
            .await
            .map_err(db_err("plugin::hooks_of"))?;
        rows.iter()
            .map(|r| {
                let s: String = r.try_get("", "slug").map_err(db_err("plugin::hooks_of"))?;
                parse_slug(&s)
            })
            .collect()
    }

    /// Deletes every `uninstalling` plugin no live row points at any more; how many went.
    pub async fn sweep(&self) -> Result<u64, StoreError> {
        let unused: Vec<String> = LIVE_TABLES
            .iter()
            .map(|t| format!("NOT EXISTS (SELECT 1 FROM {t} x WHERE x.source_plugin_id = p.id)"))
            .collect();
        let sql = format!(
            "DELETE FROM plugins p WHERE p.status = 'uninstalling' AND {}",
            unused.join(" AND ")
        );
        self.exec("plugin::sweep", &sql, Vec::new()).await
    }
}

fn to_model(row: plugins::Model) -> Result<PluginRecord, StoreError> {
    Ok(PluginRecord {
        id: row.id,
        slug: parse_slug(&row.slug)?,
        version: row.version,
        manifest: row.manifest,
        params: json_string_map(&row.params, "plugins.params")?,
        status: PluginStatus::parse(&row.status)
            .ok_or_else(|| StoreError::Malformed(format!("plugins.status {:?}", row.status)))?,
        updated_by: row.updated_by,
        installed_at: row.installed_at.with_timezone(&Utc),
        updated_at: row.updated_at.with_timezone(&Utc),
    })
}
