//! A [`Pack`] snapshot of every definition in one scope — what a write is validated against
//! (`server::api::validate_write` for a personal write, `versioning` for a space draft and an
//! approval): the same [`super::validate`] a hand-authored pack goes through.

use std::collections::{BTreeMap, BTreeSet};

use crate::model::{Scope, Tag};
use crate::store::{Conn, StoreError, Stores};

use super::convert;
use super::{Pack, PackAliasTarget, PackEndpointItem};

fn tags_to_strings(tags: &BTreeSet<Tag>) -> BTreeSet<String> {
    tags.iter().map(|t| t.0.as_str().to_owned()).collect()
}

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
    let services = stores.service().list(scope).await?;
    let mut services_map = BTreeMap::new();
    for svc in &services {
        services_map.insert(svc.slug.as_str().to_owned(), convert::service_to_pack(svc));
    }

    let tagged_calls = stores.api_call().list_all(scope).await?;
    let instances = stores.instance().list(scope).await?;
    let tagged_scripts = stores.script().list_all(scope).await?;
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
    let mut tags: BTreeSet<String> = BTreeSet::new();
    for t in &tagged_calls {
        api_calls.insert(
            t.api_call.slug.as_str().to_owned(),
            convert::api_call_to_pack(&t.api_call, &t.tags),
        );
        tags.extend(tags_to_strings(&t.tags));
    }

    let mut scripts = BTreeMap::new();
    for t in &tagged_scripts {
        scripts.insert(
            t.script.slug.as_str().to_owned(),
            convert::script_to_pack(&t.script, &t.tags),
        );
        tags.extend(tags_to_strings(&t.tags));
    }

    // A personal instance may run over a space service (identity §1); its service and methods
    // join the snapshot so references to it validate, without being written anywhere.
    let mut instances_map = BTreeMap::new();
    let mut broken = BTreeSet::new();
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
            services_map.insert(service_key, convert::service_to_pack(&svc));
            if space_calls.is_none() {
                space_calls = Some(stores.api_call().list_all(Scope::Space).await?);
            }
            for t in space_calls.iter().flatten() {
                if &t.api_call.service_slug == service_slug {
                    api_calls.insert(
                        t.api_call.slug.as_str().to_owned(),
                        convert::api_call_to_pack(&t.api_call, &t.tags),
                    );
                    tags.extend(tags_to_strings(&t.tags));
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
        tags,
    };
    Ok((pack, broken))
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

/// `pack.tags` as the union of every api_call's and script's own tags — `validate` compares the
/// two, and a snapshot always derives the vocabulary.
pub fn recompute_tags(pack: &mut Pack) {
    let mut tags = BTreeSet::new();
    for c in pack.api_calls.values() {
        tags.extend(c.tags.iter().cloned());
    }
    for s in pack.scripts.values() {
        tags.extend(s.tags.iter().cloned());
    }
    pack.tags = tags;
}

/// Validates every definition `scope` holds right now, as one pack: every problem found, as
/// messages (empty: valid). `Err` only when the definitions cannot be read.
pub async fn scope_problems<C: Conn>(
    stores: &Stores<C>,
    scope: Scope,
) -> Result<Vec<String>, StoreError> {
    let (mut pack, broken) = build_full_pack(stores, scope).await?;
    strip_broken(&mut pack, &broken);
    recompute_tags(&mut pack);
    Ok(super::validate(&pack)
        .err()
        .map(|errors| errors.iter().map(|e| e.to_string()).collect())
        .unwrap_or_default())
}
