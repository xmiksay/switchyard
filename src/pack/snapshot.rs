//! A [`Pack`] snapshot of every definition in one scope — what a write is validated against
//! (`server::api::validate_write` for a personal write, `versioning` for a space draft and an
//! approval): the same [`super::validate`] a hand-authored pack goes through.

use std::collections::{BTreeMap, BTreeSet};

use crate::model::{Scope, TagKind};
use crate::store::{Conn, StoreError, Stores};

use super::convert;
use super::{Pack, PackAliasTarget, PackEndpointItem};

/// Builds a [`Pack`] holding every definition in `scope` (the space or one personal space) —
/// the "current state of the world" a pending change is validated against. Scoped, not the
/// whole database: a definition references only definitions in its own scope, so the snapshot a
/// form submission is checked against must never let another scope's slugs or references in.
///
/// Also returns the scope's broken instances (their service was deleted), which a pack cannot
/// express: they are left out, and [`strip_broken`] drops the references to them.
pub async fn build_full_pack<C: Conn>(
    stores: &Stores<C>,
    scope: Scope,
) -> Result<(Pack, BTreeSet<String>), StoreError> {
    let (pack, broken, _) = snapshot(stores, scope).await?;
    Ok((pack, broken))
}

/// The space services and api_calls a personal scope's instances borrow into its snapshot:
/// validated with it, but not its own (#88).
type Borrowed = BTreeSet<(TagKind, String)>;

/// [`build_full_pack`], plus what it [`Borrowed`].
async fn snapshot<C: Conn>(
    stores: &Stores<C>,
    scope: Scope,
) -> Result<(Pack, BTreeSet<String>, Borrowed), StoreError> {
    let services = stores.service().list(scope).await?;
    let mut services_map = BTreeMap::new();
    for svc in &services {
        services_map.insert(svc.slug.as_str().to_owned(), convert::service_to_pack(svc));
    }

    let calls = stores.api_call().list_all(scope).await?;
    let instances = stores.instance().list(scope).await?;
    let script_defs = stores.script().list_all(scope).await?;
    let endpoints = stores.endpoint().list_all(scope).await?;
    let commands = stores
        .command()
        .list_all(scope)
        .await?
        .iter()
        .map(|c| (c.slug.as_str().to_owned(), convert::command_to_pack(c)))
        .collect();
    let skills = stores
        .skill()
        .list_all(scope)
        .await?
        .into_iter()
        .map(|s| (s.slug.as_str().to_owned(), s.spec))
        .collect();
    let agents = stores
        .agent()
        .list_all(scope)
        .await?
        .into_iter()
        .map(|a| (a.slug.as_str().to_owned(), a.spec))
        .collect();

    let mut api_calls = BTreeMap::new();
    for c in &calls {
        api_calls.insert(c.slug.as_str().to_owned(), convert::api_call_to_pack(c));
    }

    let mut scripts = BTreeMap::new();
    for s in &script_defs {
        scripts.insert(s.slug.as_str().to_owned(), convert::script_to_pack(s));
    }

    // A personal instance may run over a space service (identity §1); its service and methods
    // join the snapshot so references to it validate, without being written anywhere.
    let mut instances_map = BTreeMap::new();
    let mut broken = BTreeSet::new();
    let mut borrowed = Borrowed::new();
    // Read once, on the first space service a personal instance uses.
    let mut space_calls = None;
    for i in &instances {
        let (Some(packed), Some(service_slug)) =
            (convert::instance_to_pack(i), i.service_slug.as_ref())
        else {
            broken.insert(i.slug.as_str().to_owned());
            continue;
        };
        instances_map.insert(i.slug.as_str().to_owned(), packed);
        let service_key = service_slug.as_str().to_owned();
        if services_map.contains_key(&service_key) {
            continue;
        }
        if let Some(svc) = stores
            .service()
            .get_by_slug(Scope::Space, service_slug)
            .await?
        {
            services_map.insert(service_key.clone(), convert::service_to_pack(&svc));
            borrowed.insert((TagKind::Service, service_key));
            if space_calls.is_none() {
                space_calls = Some(stores.api_call().list_all(Scope::Space).await?);
            }
            for c in space_calls.iter().flatten() {
                if &c.service_slug == service_slug {
                    api_calls.insert(c.slug.as_str().to_owned(), convert::api_call_to_pack(c));
                    borrowed.insert((TagKind::ApiCall, c.slug.as_str().to_owned()));
                }
            }
        }
    }

    let mut endpoints_map = BTreeMap::new();
    for e in &endpoints {
        endpoints_map.insert(e.slug.as_str().to_owned(), convert::endpoint_to_pack(e));
    }

    let pack = Pack {
        version: super::PACK_VERSION,
        services: services_map,
        api_calls,
        instances: instances_map,
        scripts,
        commands,
        endpoints: endpoints_map,
        skills,
        agents,
        legacy_tags: None,
    };
    Ok((pack, broken, borrowed))
}

/// Drops every endpoint item, alias and script manifest entry naming a broken instance, so a
/// broken instance its owner has not cleaned up yet never blocks an unrelated write — nor an
/// edit of the very endpoint or script that still lists it (resolve tolerates it).
pub fn strip_broken(pack: &mut Pack, broken: &BTreeSet<String>) {
    for e in pack.endpoints.values_mut() {
        e.items
            .retain(|item| !matches!(item, PackEndpointItem::Instance(i) if broken.contains(i)));
        e.aliases.retain(|_, target| {
            !matches!(target, PackAliasTarget::Method { instance, .. } if broken.contains(instance))
        });
    }
    for s in pack.scripts.values_mut() {
        s.instances.retain(|i| !broken.contains(i));
    }
}

/// Validates every definition `scope` holds right now, as one pack: every problem found (empty:
/// valid). A problem of a space service or api_call a personal scope only borrows is the space's,
/// not this scope's (#88): left out. `Err` only when the definitions cannot be read.
pub async fn scope_problems<C: Conn>(
    stores: &Stores<C>,
    scope: Scope,
) -> Result<Vec<super::ValidationError>, StoreError> {
    let (mut pack, broken, borrowed) = snapshot(stores, scope).await?;
    strip_broken(&mut pack, &broken);
    let mut problems = super::validate(&pack).err().unwrap_or_default();
    problems.retain(|e| {
        e.subject()
            .is_none_or(|(kind, slug)| !borrowed.contains(&(kind, slug.to_owned())))
    });
    Ok(problems)
}
