//! The wire shapes of `server::api::plugins`: the catalog joined with what is installed. A
//! plugin no longer in the binary still shows (from its row) and can be uninstalled; one never
//! installed shows from the catalog.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::model::{PluginRecord, Slug, TagKind};
use crate::plugin::{self, ConfigItem, Manifest, PluginObject, catalog};
use crate::server::state::AppState;

use super::ApiError;

#[derive(Debug, Serialize)]
pub struct Installed {
    version: String,
    /// `installed` | `uninstalling`.
    status: &'static str,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct PluginSummary {
    pub(crate) slug: String,
    pub(crate) description: String,
    /// The catalog's version; `None` when the plugin is no longer in the binary.
    pub(crate) available_version: Option<String>,
    pub(crate) installed: Option<Installed>,
    /// Drafts of its objects waiting for approval.
    pub(crate) pending_changes: usize,
    /// `token` configs without a value.
    pub(crate) missing_config: BTreeSet<String>,
    /// Its tags (#53); only an installed plugin carries any.
    pub(crate) tags: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct ConfigView {
    key: String,
    /// `token` | `base_url`.
    kind: &'static str,
    description: Option<String>,
    /// `token`: whether a value is stored (never the value, I4).
    #[serde(skip_serializing_if = "Option::is_none")]
    has_value: Option<bool>,
    /// `base_url`: the default and the value in use.
    #[serde(skip_serializing_if = "Option::is_none")]
    default: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct HookView {
    slug: String,
    url: String,
    enabled: bool,
    has_secret: bool,
    script: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct PluginDetail {
    #[serde(flatten)]
    summary: PluginSummary,
    setup: String,
    /// The catalog's manifest (else the installed one).
    manifest: String,
    config: Vec<ConfigView>,
    objects: Vec<PluginObject>,
    hooks: Vec<HookView>,
}

fn store(e: crate::store::StoreError) -> ApiError {
    ApiError::from_store(e)
}

/// The manifest to describe a plugin by: the catalog's, else the one it was installed from.
fn manifest_of(slug: &str, row: Option<&PluginRecord>) -> Option<(Manifest, String)> {
    if let Some(entry) = catalog::shared().get(slug) {
        return Some((entry.manifest.clone(), entry.yaml.clone()));
    }
    let row = row?;
    Manifest::parse(&row.manifest)
        .ok()
        .map(|m| (m, row.manifest.clone()))
}

/// `tags`: the plugin's, read by the caller — one query for a whole list.
async fn summary(
    state: &AppState,
    slug: &str,
    row: Option<&PluginRecord>,
    manifest: Option<&Manifest>,
    tags: Vec<String>,
) -> Result<PluginSummary, ApiError> {
    let stores = state.stores();
    let (pending_changes, missing_config) = match (row, manifest) {
        (Some(row), Some(m)) => (
            plugin::objects(&stores, row.id)
                .await
                .map_err(store)?
                .iter()
                .filter(|o| o.state != plugin::ObjectState::Live)
                .count(),
            plugin::missing_config(&stores, m).await.map_err(store)?,
        ),
        _ => (0, BTreeSet::new()),
    };
    Ok(PluginSummary {
        slug: slug.to_owned(),
        description: manifest.map(|m| m.description.clone()).unwrap_or_default(),
        available_version: catalog::shared()
            .get(slug)
            .map(|e| e.manifest.version.clone()),
        installed: row.map(|r| Installed {
            version: r.version.clone(),
            status: r.status.as_str(),
            updated_at: r.updated_at,
        }),
        pending_changes,
        missing_config,
        tags,
    })
}

pub async fn summaries(state: &AppState) -> Result<Vec<PluginSummary>, ApiError> {
    let rows: BTreeMap<String, PluginRecord> = state
        .stores()
        .plugin()
        .list()
        .await
        .map_err(store)?
        .into_iter()
        .map(|r| (r.slug.as_str().to_owned(), r))
        .collect();
    let names: BTreeSet<String> = catalog::shared()
        .entries
        .keys()
        .cloned()
        .chain(rows.keys().cloned())
        .collect();
    let mut tags = state
        .stores()
        .tag()
        .of_keys(TagKind::Plugin, names.iter().cloned().collect())
        .await
        .map_err(store)?;
    let mut out = Vec::new();
    for name in names {
        let row = rows.get(&name);
        let manifest = manifest_of(&name, row).map(|(m, _)| m);
        let tags = tags.remove(&name).unwrap_or_default();
        out.push(summary(state, &name, row, manifest.as_ref(), tags).await?);
    }
    Ok(out)
}

pub async fn detail(state: &AppState, slug: &Slug) -> Result<Option<PluginDetail>, ApiError> {
    let stores = state.stores();
    let row = stores.plugin().get(slug).await.map_err(store)?;
    let Some((manifest, yaml)) = manifest_of(slug.as_str(), row.as_ref()) else {
        return Ok(None);
    };
    let tags = stores
        .tag()
        .of_object(TagKind::Plugin, slug.as_str())
        .await
        .map_err(store)?;
    let summary = summary(state, slug.as_str(), row.as_ref(), Some(&manifest), tags).await?;
    let mut config = Vec::new();
    for (key, item) in &manifest.config {
        config.push(match item {
            ConfigItem::Token(t) => {
                let has_value = match manifest.authorization_slug(key).parse::<Slug>() {
                    Ok(a) => plugin::has_value(&stores, &a).await.map_err(store)?,
                    Err(_) => false,
                };
                ConfigView {
                    key: key.clone(),
                    kind: "token",
                    description: t.description.clone(),
                    has_value: Some(has_value),
                    default: None,
                    value: None,
                }
            }
            ConfigItem::BaseUrl(b) => ConfigView {
                key: key.clone(),
                kind: "base_url",
                description: b.description.clone(),
                has_value: None,
                default: Some(b.default.clone()),
                value: row.as_ref().and_then(|r| r.params.get(key).cloned()),
            },
        });
    }
    let (objects, hooks) = match &row {
        None => (Vec::new(), Vec::new()),
        Some(r) => {
            let mut hooks = Vec::new();
            for h in stores.plugin().hooks_of(r.id).await.map_err(store)? {
                if let Some(hook) = stores.hook().get(&h).await.map_err(store)? {
                    hooks.push(HookView {
                        slug: h.as_str().to_owned(),
                        url: format!(
                            "{}/hooks/{}",
                            state.cfg.base_url.trim_end_matches('/'),
                            h.as_str()
                        ),
                        enabled: hook.enabled,
                        has_secret: hook.has_secret,
                        script: hook.target.map(|t| t.script.as_str().to_owned()),
                    });
                }
            }
            (plugin::objects(&stores, r.id).await.map_err(store)?, hooks)
        }
    };
    Ok(Some(PluginDetail {
        summary,
        setup: manifest.setup.clone(),
        manifest: yaml,
        config,
        objects,
        hooks,
    }))
}
