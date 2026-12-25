//! Installing, updating and configuring a plugin is one idempotent operation (T4): [`apply`].
//! Everything runs in **one transaction** under the drafts lock (T1): the plugin row, the drafts
//! of its objects (each with `source_plugin_id`), an approved authorization's new credential and
//! its hooks. A dry run does all of it and rolls back, so its report is exactly what an apply
//! would do.
//!
//! The plugin owns its objects (Rozhodnutí 5/O4): their content is the manifest's, a local edit
//! is overwritten by the next apply (the approver sees the diff). An instance keeps the
//! authorization and origin a human bound (I5). Objects a new version no longer has are
//! tombstoned; hooks are not versioned (`admin`) and change at once.

use std::collections::{BTreeMap, BTreeSet};

use sea_orm::TransactionTrait;
use uuid::Uuid;

use crate::model::{ObjectKind, Origin, Scope, Slug};
use crate::pack::{Pack, PackService, convert};
use crate::store::{PluginWrite, StoreError, Stores, db_err};
use crate::versioning::content::Content;
use crate::versioning::{self, ObjectVersions};

use super::conflicts::{self, Heads, Wanted};
use super::hooks;
use super::manifest::{ConfigItem, Manifest};
use super::plan::Plan;
use super::report::{ApplyInput, ApplyReport, PluginError};

pub(super) fn origin_of(svc: &PackService) -> Option<Origin> {
    convert::parse_url(&svc.base_url)
        .ok()
        .and_then(|u| Origin::of(&u).ok())
}

pub(super) fn slug(s: &str) -> Result<Slug, PluginError> {
    s.parse()
        .map_err(|_| PluginError::Invalid(vec![format!("{s:?} is not a valid slug")]))
}

pub(super) async fn load_heads<C: crate::store::Conn>(tx: &Stores<C>) -> Result<Heads, StoreError> {
    let mut heads = Heads::new();
    for kind in ObjectKind::ALL {
        heads.insert(kind, versioning::objects(tx, kind).await?);
    }
    Ok(heads)
}

pub(super) fn head<'a>(
    heads: &'a Heads,
    kind: ObjectKind,
    slug: &Slug,
) -> Option<&'a ObjectVersions> {
    heads.get(&kind).and_then(|m| m.get(slug))
}

pub(super) fn head_content(heads: &Heads, kind: ObjectKind, slug: &Slug) -> Option<Content> {
    head(heads, kind, slug).and_then(|o| o.head_content().ok().flatten())
}

/// The `token` config key whose authorization an instance gets.
pub(super) fn token_key_of<'a>(manifest: &'a Manifest, instance: &str) -> Option<&'a String> {
    manifest.config.iter().find_map(|(k, c)| match c {
        ConfigItem::Token(t) if t.instances.contains(instance) => Some(k),
        _ => None,
    })
}

fn wanted(manifest: &Manifest, pack: &Pack) -> Result<Wanted, PluginError> {
    let mut objects = BTreeSet::new();
    for s in pack.services.keys() {
        objects.insert((ObjectKind::Service, slug(s)?));
    }
    for s in pack.instances.keys() {
        objects.insert((ObjectKind::Instance, slug(s)?));
    }
    for s in pack.scripts.keys() {
        objects.insert((ObjectKind::Script, slug(s)?));
    }
    for s in pack.endpoints.keys() {
        objects.insert((ObjectKind::Endpoint, slug(s)?));
    }
    for (key, c) in &manifest.config {
        if matches!(c, ConfigItem::Token(_)) {
            objects.insert((
                ObjectKind::Authorization,
                slug(&manifest.authorization_slug(key))?,
            ));
        }
    }
    Ok(Wanted {
        objects,
        api_calls: pack
            .api_calls
            .iter()
            .map(|(k, c)| (k.clone(), c.service.clone()))
            .collect(),
        hooks: manifest
            .hooks
            .keys()
            .map(|h| slug(h))
            .collect::<Result<_, _>>()?,
    })
}

/// Installs, updates or configures `manifest` in the space as `author` (`None`: the CLI).
pub async fn apply(
    stores: &Stores,
    author: Option<Uuid>,
    manifest: &Manifest,
    yaml: &str,
    input: ApplyInput,
    dry_run: bool,
) -> Result<ApplyReport, PluginError> {
    manifest
        .validate(&manifest.plugin)
        .map_err(PluginError::Invalid)?;
    for key in input.secrets.keys() {
        if !matches!(manifest.config.get(key), Some(ConfigItem::Token(_))) {
            return Err(PluginError::Invalid(vec![format!(
                "{key:?} is not a token of this plugin"
            )]));
        }
    }
    let plugin_slug = slug(&manifest.plugin)?;

    let txn = stores.db().begin().await.map_err(db_err("plugin::apply"))?;
    let tx = stores.in_txn(&txn);
    tx.version().lock().await?;
    let installed = tx.plugin().list().await?;
    let names: BTreeMap<Uuid, Slug> = installed.iter().map(|p| (p.id, p.slug.clone())).collect();
    let row = installed.iter().find(|p| p.slug == plugin_slug);
    let ours = row.map(|p| p.id);
    // A parameter not given keeps its stored value; an empty one goes back to the default. A
    // stored key this version no longer has is dropped, or no update could ever pass (only what
    // the caller sends is refused as unknown).
    let mut params = row.map(|p| p.params.clone()).unwrap_or_default();
    params.retain(|k, _| matches!(manifest.config.get(k), Some(ConfigItem::BaseUrl(_))));
    for (k, v) in &input.params {
        if v.is_empty() {
            params.remove(k);
        } else {
            params.insert(k.clone(), v.clone());
        }
    }
    let pack = manifest
        .resolved_pack(&params)
        .map_err(PluginError::Invalid)?;
    let heads = load_heads(&tx).await?;
    let want = wanted(manifest, &pack)?;
    let found = conflicts::find(&tx, &heads, ours, &names, &want).await?;
    if !found.is_empty() {
        return Err(PluginError::Conflicts(found));
    }

    let row = tx
        .plugin()
        .upsert(
            &plugin_slug,
            &PluginWrite {
                version: manifest.version.clone(),
                manifest: yaml.to_owned(),
                params,
                updated_by: author,
            },
        )
        .await?;
    let mut report = ApplyReport {
        plugin: manifest.plugin.clone(),
        version: manifest.version.clone(),
        dry_run,
        ..Default::default()
    };
    let mut plan = Plan {
        heads: &heads,
        id: row.id,
        changes: Vec::new(),
        report: &mut report,
    };
    let credentials = plan.authorizations(&tx, manifest, &input).await?;
    plan.services(&tx, &pack).await?;
    plan.instances(manifest, &pack, &credentials)?;
    for (s, script) in &pack.scripts {
        plan.push(slug(s)?, Content::Script(script.clone()))?;
    }
    for (s, endpoint) in &pack.endpoints {
        plan.push(slug(s)?, Content::Endpoint(endpoint.clone()))?;
    }
    plan.tombstones(&want.objects);
    let changes = std::mem::take(&mut plan.changes);
    if !changes.is_empty() {
        versioning::propose_in(stores, &txn, author, changes).await?;
    }
    // T7: an approved authorization's credential changes at once (the API purges nothing: a
    // `token` authorization mints no cached token).
    for (auth, secret) in &credentials.now {
        tx.authorization()
            .set_credential(Scope::Space, auth, Some(&secret.value), secret.expires_at)
            .await?;
    }
    report.missing = credentials.missing;
    report.hooks = hooks::sync(&tx, manifest, row.id, author).await?;
    if !dry_run {
        txn.commit().await.map_err(db_err("plugin::apply"))?;
    }
    Ok(report)
}
