//! Writes versions into the live tables through the ordinary stores — the one writer of a space
//! row (R2c/T1). Upserts go in dependency order (external app → … → endpoint, and an endpoint after
//! the endpoints it nests and the scripts after the endpoints they call, roadmap 2d), tombstones
//! in the reverse, so no foreign key ever trips mid-way. Each row is stamped with its version id; the
//! generation bump is the caller's, once.
//!
//! The caller owns the transaction: approval commits it, a draft validation or a draft plan rolls
//! it back.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::model::{ObjectKey, ObjectKind, Scope, Slug, VersionRecord};
use crate::store::{Conn, StoreError, Stores, Writes};

use super::content::{Content, ContentError, command_to_model, endpoint_to_model, script_to_model};

/// A version that cannot be written, naming it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[error("{kind} {slug:?}: {message}")]
pub struct MaterializeError {
    pub kind: ObjectKind,
    pub slug: String,
    pub message: String,
}

impl MaterializeError {
    fn of(v: &VersionRecord, message: impl ToString) -> Self {
        Self {
            kind: v.kind,
            slug: v.slug.as_str().to_owned(),
            message: message.to_string(),
        }
    }
}

/// Writes `versions` (any order) into the live tables of `stores`' transaction.
pub async fn materialize<C: Conn>(
    stores: &Stores<C>,
    versions: &[&VersionRecord],
) -> Result<(), MaterializeError> {
    let mut by_key: Vec<&VersionRecord> = versions.to_vec();
    by_key.sort_by_key(|v| (v.kind, v.slug.clone()));
    let nodes: Vec<ObjectKey> = by_key.iter().map(|v| v.key()).collect();
    let edges: BTreeMap<ObjectKey, BTreeSet<ObjectKey>> = by_key
        .iter()
        .map(|v| (v.key(), super::content::refs_of(v.kind, &v.content)))
        .collect();
    let order = crate::model::graph::dependency_order(&nodes, &edges).map_err(|cycle| {
        let first = by_key.first();
        MaterializeError {
            kind: first.map_or(ObjectKind::Endpoint, |v| v.kind),
            slug: first
                .map(|v| v.slug.as_str().to_owned())
                .unwrap_or_default(),
            message: super::draft_persist::cycle_message(&cycle),
        }
    })?;
    let ordered: Vec<&VersionRecord> = order
        .iter()
        .filter_map(|k| by_key.iter().find(|v| &v.key() == k).copied())
        .collect();
    for v in ordered.iter().filter(|v| !v.deleted) {
        upsert(stores, v)
            .await
            .map_err(|e| MaterializeError::of(v, e))?;
    }
    for v in ordered.iter().rev().filter(|v| v.deleted) {
        remove(stores, v)
            .await
            .map_err(|e| MaterializeError::of(v, e))?;
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
enum Error {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Content(#[from] ContentError),
}

fn stamped<C: Conn>(stores: &Stores<C>, v: &VersionRecord) -> Stores<C> {
    stores.with_writes(Writes {
        stamp: Some(v.id),
        deferred_bump: true,
    })
}

/// Whether the live space row exists. A personal object holding the slug is a conflict: slugs
/// are unique across every scope (R2c/T8).
fn exists(kind: &str, slug: &Slug, scope: Option<Scope>) -> Result<bool, StoreError> {
    match scope {
        None => Ok(false),
        Some(Scope::Space) => Ok(true),
        Some(Scope::User(_)) => Err(crate::store::slug_taken(kind, slug)),
    }
}

async fn upsert<C: Conn>(stores: &Stores<C>, v: &VersionRecord) -> Result<(), Error> {
    write(stores, v).await?;
    // Provenance (Fáze 5) rides outside the content: copied onto the row the version just wrote.
    stores.plugin().stamp_live(v.kind, v.id, v.plugin).await?;
    Ok(())
}

async fn write<C: Conn>(stores: &Stores<C>, v: &VersionRecord) -> Result<(), Error> {
    let s = stamped(stores, v);
    let slug = &v.slug;
    match Content::parse(v.kind, &v.content)? {
        Content::ExternalApp(c) => {
            let mut app = c.to_model(slug)?;
            let store = s.external_app();
            if exists("external app", slug, store.scope_of(slug).await?)? {
                store.update(&app).await?;
            } else {
                app.client_secret = s.version().sidecar(v.id).await?.0;
                store.create(&app).await?;
            }
        }
        Content::Authorization(c) => {
            let mut auth = c.to_model(slug)?;
            let store = s.authorization();
            if exists("authorization", slug, store.scope_of(slug).await?)? {
                // Expiry and credential are the live row's own (R2c/T7): keep them.
                if let Some(live) = store.get(Scope::Space, slug).await? {
                    auth.expires_at = live.expires_at;
                }
                store.update(&auth).await?;
            } else {
                let (secret, expires_at) = s.version().sidecar(v.id).await?;
                auth.credential = secret;
                auth.expires_at = expires_at;
                store.create(&auth).await?;
            }
        }
        Content::Service(c) => {
            let (service, calls) = c.to_models(slug)?;
            let store = s.service();
            let api = s.api_call();
            let existing: BTreeSet<Slug> = if exists("service", slug, store.scope_of(slug).await?)?
            {
                store.update(&service).await?;
                let id = store.id_by_slug(Scope::Space, slug).await?;
                api.list_for_service(id)
                    .await?
                    .into_iter()
                    .map(|c| c.slug)
                    .collect()
            } else {
                store.create(&service).await?;
                BTreeSet::new()
            };
            let wanted: BTreeSet<&Slug> = calls.iter().map(|(c, _)| &c.slug).collect();
            for gone in existing.iter().filter(|e| !wanted.contains(e)) {
                api.delete(Scope::Space, slug, gone).await?;
            }
            for (call, tags) in &calls {
                if existing.contains(&call.slug) {
                    api.update(call, tags).await?;
                } else {
                    api.create(call, tags).await?;
                }
            }
        }
        Content::Instance(c) => {
            let instance = c.to_model(slug)?;
            let store = s.instance();
            if exists("instance", slug, store.scope_of(slug).await?)? {
                store.update(&instance).await?;
            } else {
                store.create(&instance).await?;
            }
        }
        Content::Command(c) => {
            let command = command_to_model(slug, &c)?;
            let store = s.command();
            if exists("command", slug, store.scope_of(slug).await?)? {
                store.update(&command).await?;
            } else {
                store.create(&command).await?;
            }
        }
        Content::Skill(spec) => {
            let store = s.skill();
            let create = !exists("skill", slug, store.scope_of(slug).await?)?;
            let def = crate::agent::SkillDef {
                scope: Scope::Space,
                slug: slug.clone(),
                spec,
            };
            store.put(&def, create).await?;
        }
        Content::Agent(spec) => {
            let store = s.agent();
            let create = !exists("agent", slug, store.scope_of(slug).await?)?;
            let def = crate::agent::AgentDef {
                scope: Scope::Space,
                slug: slug.clone(),
                spec,
            };
            store.put(&def, create).await?;
        }
        Content::Script(c) => {
            let (script, tags) = script_to_model(slug, &c)?;
            let store = s.script();
            if exists("script", slug, store.scope_of(slug).await?)? {
                store.update(&script, &tags).await?;
            } else {
                store.create(&script, &tags).await?;
            }
        }
        Content::Endpoint(c) => {
            let endpoint = endpoint_to_model(slug, &c)?;
            let store = s.endpoint();
            if exists("endpoint", slug, store.scope_of(slug).await?)? {
                store.update(&endpoint).await?;
            } else {
                store.create(&endpoint).await?;
            }
        }
    }
    Ok(())
}

async fn remove<C: Conn>(stores: &Stores<C>, v: &VersionRecord) -> Result<(), Error> {
    let s = stamped(stores, v);
    let slug = &v.slug;
    let space = Scope::Space;
    match v.kind {
        ObjectKind::ExternalApp => s.external_app().delete(space, slug).await?,
        ObjectKind::Authorization => {
            s.authorization().delete(space, slug).await?;
        }
        ObjectKind::Service => s.service().delete(space, slug).await?,
        ObjectKind::Instance => s.instance().delete(space, slug).await?,
        ObjectKind::Command => s.command().delete(space, slug).await?,
        ObjectKind::Skill => s.skill().delete(space, slug).await?,
        ObjectKind::Agent => s.agent().delete(space, slug).await?,
        ObjectKind::Script => s.script().delete(space, slug).await?,
        ObjectKind::Endpoint => s.endpoint().delete(space, slug).await?,
    }
    Ok(())
}
