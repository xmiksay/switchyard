//! Shared by the Fáze 5 tests (`tests/plugins_*.rs`): the 2d world (`nested_support`) plus the
//! test-only plugin `example` (`tests/fixtures/plugins/example{,-v2}/plugin.yaml`) applied outside
//! the catalog, its `base_url` pointed at the world's fixture upstream.
#![allow(dead_code)]

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use sea_orm::{ConnectionTrait, Statement};
use uuid::Uuid;

use switchyard::model::{ObjectKind, Slug, VersionRecord, VersionStatus};
use switchyard::plugin::{
    self, ApplyInput, ApplyReport, Change, Manifest, PluginError, SecretInput,
};
use switchyard::secret::Secret;

use crate::nested_support::World;

pub const V1: &str = include_str!("../fixtures/plugins/example/plugin.yaml");
pub const V2: &str = include_str!("../fixtures/plugins/example-v2/plugin.yaml");
/// The value given for the plugin's `token` config.
pub const TOKEN: &str = "plugin-token-value-that-must-stay-sealed";

pub fn slug(s: &str) -> Slug {
    s.parse().expect("valid slug")
}

pub fn manifest(yaml: &str) -> Manifest {
    Manifest::parse(yaml).expect("the fixture parses")
}

/// The input: `base_url` = the fixture upstream, and `token` when given.
pub fn input(w: &World, token: Option<&str>) -> ApplyInput {
    let mut params = BTreeMap::new();
    params.insert(
        "base_url".to_owned(),
        w.fixture
            .base_url()
            .as_str()
            .trim_end_matches('/')
            .to_owned(),
    );
    let mut secrets = BTreeMap::new();
    if let Some(t) = token {
        secrets.insert(
            "token".to_owned(),
            SecretInput {
                value: Secret::for_tests(t),
                expires_at: None,
            },
        );
    }
    ApplyInput { params, secrets }
}

/// Applies `yaml` as the admin.
pub async fn apply_with(
    w: &World,
    yaml: &str,
    input: ApplyInput,
    dry_run: bool,
) -> Result<ApplyReport, PluginError> {
    plugin::apply(
        &w.stores,
        Some(w.admin_id),
        &manifest(yaml),
        yaml,
        input,
        dry_run,
    )
    .await
}

pub async fn apply(
    w: &World,
    yaml: &str,
    token: Option<&str>,
    dry_run: bool,
) -> Result<ApplyReport, PluginError> {
    apply_with(w, yaml, input(w, token), dry_run).await
}

pub async fn plugin_id(w: &World) -> Result<Uuid> {
    Ok(w.stores
        .plugin()
        .get(&slug("example"))
        .await?
        .context("the plugin is installed")?
        .id)
}

/// `source_plugin_id` of the space row `slug` in `table`: `None` when there is no such row.
pub async fn live_plugin(w: &World, table: &str, slug: &str) -> Result<Option<Option<Uuid>>> {
    let row = w
        .db
        .conn
        .query_one(Statement::from_sql_and_values(
            w.db.conn.get_database_backend(),
            format!("SELECT source_plugin_id FROM {table} WHERE slug = $1 AND owner_id IS NULL"),
            [slug.into()],
        ))
        .await?;
    Ok(match row {
        None => None,
        Some(r) => Some(r.try_get::<Option<Uuid>>("", "source_plugin_id")?),
    })
}

/// Every pending version.
pub async fn pending(w: &World) -> Result<Vec<VersionRecord>> {
    Ok(w.stores
        .version()
        .current()
        .await?
        .into_iter()
        .filter(|v| v.status == VersionStatus::Pending)
        .collect())
}

/// The pending version of `kind`/`slug`.
pub async fn pending_of(w: &World, kind: ObjectKind, s: &str) -> Result<Option<VersionRecord>> {
    Ok(pending(w)
        .await?
        .into_iter()
        .find(|v| v.kind == kind && v.slug.as_str() == s))
}

/// Every row of every table, as text: a secret must be nowhere in it (sealed columns hold only
/// ciphertext).
pub async fn db_text(w: &World) -> Result<String> {
    let tables =
        w.db.conn
            .query_all(Statement::from_string(
                w.db.conn.get_database_backend(),
                "SELECT tablename::text AS t FROM pg_tables WHERE schemaname = 'public'",
            ))
            .await?;
    let mut out = String::new();
    for t in tables {
        let table: String = t.try_get("", "t")?;
        let rows =
            w.db.conn
                .query_all(Statement::from_string(
                    w.db.conn.get_database_backend(),
                    format!("SELECT row_to_json(x)::text AS j FROM \"{table}\" x"),
                ))
                .await?;
        for r in rows {
            out.push_str(&r.try_get::<String>("", "j")?);
            out.push('\n');
        }
    }
    Ok(out)
}

/// The report's change for `kind`/`slug`.
pub fn change_of(report: &ApplyReport, kind: &str, s: &str) -> Option<Change> {
    report
        .objects
        .iter()
        .chain(&report.hooks)
        .find(|o| o.kind == kind && o.slug == s)
        .map(|o| o.change)
}
