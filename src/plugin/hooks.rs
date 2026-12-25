//! A plugin's hooks (not versioned: `admin`'s, changed at once). A new one arrives **disabled,
//! without a target and without a secret** (T3) — `admin` sets the secret, picks the approved
//! script that handles it and enables it through the ordinary hooks API. An update changes only
//! its `verify` (and description); secret, target and `enabled` stay. A hook the manifest no
//! longer has is deleted, its deliveries with it.

use uuid::Uuid;

use crate::model::{HookLimits, Scope, Slug};
use crate::store::{Conn, HookWrite, StoreError, Stores};

use super::manifest::Manifest;
use super::report::{Change, ObjectChange, PluginError};

fn change(slug: &Slug, change: Change) -> ObjectChange {
    ObjectChange {
        kind: "hook",
        slug: slug.as_str().to_owned(),
        change,
    }
}

pub(super) async fn sync<C: Conn>(
    tx: &Stores<C>,
    manifest: &Manifest,
    plugin: Uuid,
    author: Option<Uuid>,
) -> Result<Vec<ObjectChange>, PluginError> {
    let mut out = Vec::new();
    let hooks = tx.hook();
    for (name, h) in &manifest.hooks {
        let slug: Slug = name
            .parse()
            .map_err(|_| PluginError::Invalid(vec![format!("hook {name:?} is no slug")]))?;
        let verify = manifest.hook_verify(name).map_err(PluginError::Invalid)?;
        match hooks.get(&slug).await? {
            Some(existing) => {
                if existing.verify == verify && existing.description == h.description {
                    out.push(change(&slug, Change::Unchanged));
                    continue;
                }
                let write = HookWrite {
                    description: h.description.clone(),
                    script: existing.target.map(|t| t.script),
                    verify,
                    limits: existing.limits,
                    enabled: existing.enabled,
                };
                hooks.update(existing.id, &write).await?;
                out.push(change(&slug, Change::Updated));
            }
            None => {
                let write = HookWrite {
                    description: h.description.clone(),
                    script: None,
                    verify,
                    limits: HookLimits::default(),
                    enabled: false,
                };
                let created = hooks.create(&slug, Scope::Space, &write, author).await?;
                tx.plugin().stamp_hook(created.id, plugin).await?;
                out.push(change(&slug, Change::Created));
            }
        }
    }
    for slug in tx.plugin().hooks_of(plugin).await? {
        if !manifest.hooks.contains_key(slug.as_str()) {
            out.extend(delete(tx, &slug).await?);
        }
    }
    Ok(out)
}

/// Deletes hook `slug` (its deliveries cascade).
pub(super) async fn delete<C: Conn>(
    tx: &Stores<C>,
    slug: &Slug,
) -> Result<Option<ObjectChange>, StoreError> {
    let Some(hook) = tx.hook().get(slug).await? else {
        return Ok(None);
    };
    tx.hook().delete(hook.id).await?;
    Ok(Some(change(slug, Change::Deleted)))
}
