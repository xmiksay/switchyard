//! What a plugin looks like in the space right now: its objects (live, pending, being deleted),
//! how many drafts wait, and which `token` configs hold no value — for the API and the CLI.

use std::collections::BTreeSet;

use serde::Serialize;
use uuid::Uuid;

use crate::model::{ObjectKind, Scope, Slug};
use crate::store::{StoreError, Stores};

use super::apply::load_heads;
use super::manifest::{ConfigItem, Manifest};
use super::report::owner_of;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ObjectState {
    Live,
    Pending,
    Deleting,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PluginObject {
    pub kind: ObjectKind,
    pub slug: String,
    pub state: ObjectState,
}

/// Every space object whose current version came from plugin `id`.
pub async fn objects(stores: &Stores, id: Uuid) -> Result<Vec<PluginObject>, StoreError> {
    let mut out = Vec::new();
    for (kind, objects) in load_heads(stores).await? {
        for (slug, o) in objects {
            if owner_of(&o) != Some(Some(id)) {
                continue;
            }
            let state = match &o.pending {
                Some(p) if p.deleted => ObjectState::Deleting,
                Some(_) => ObjectState::Pending,
                None => ObjectState::Live,
            };
            out.push(PluginObject {
                kind,
                slug: slug.as_str().to_owned(),
                state,
            });
        }
    }
    Ok(out)
}

/// The `token` configs of `manifest` whose authorization holds no value (live or drafted).
pub async fn missing_config(
    stores: &Stores,
    manifest: &Manifest,
) -> Result<BTreeSet<String>, StoreError> {
    let mut out = BTreeSet::new();
    for (key, item) in &manifest.config {
        if !matches!(item, ConfigItem::Token(_)) {
            continue;
        }
        let Ok(slug) = manifest.authorization_slug(key).parse::<Slug>() else {
            continue;
        };
        if !has_value(stores, &slug).await? {
            out.insert(key.clone());
        }
    }
    Ok(out)
}

/// Whether the space authorization `slug` holds a credential, live or riding with its draft.
pub async fn has_value(stores: &Stores, slug: &Slug) -> Result<bool, StoreError> {
    if let Some(a) = stores.authorization().get(Scope::Space, slug).await? {
        return Ok(a.credential.is_some());
    }
    let o = crate::versioning::object(stores, ObjectKind::Authorization, slug).await?;
    Ok(o.pending.is_some_and(|p| p.has_sealed && !p.deleted))
}
