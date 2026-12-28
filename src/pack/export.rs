//! Walks one endpoint's items into a self-contained [`Pack`]: its instances (listed, and named by
//! its scripts' manifests), their services with every api_call (an instance's methods are all of
//! its service's api_calls), its scripts, and every endpoint it reaches in its own scope (nested,
//! or named by a script's `endpoints`; roadmap 2d). A space endpoint reached from a personal one
//! stays a slug: importing the pack needs it to exist. A pack that imports into a plan-resolvable state is
//! the whole point (see [`super::import`]'s highest-value test), so a missing dependency here is
//! an error, not a warning.
//!
//! **A pack carries no authorization at all**: an instance travels as its service and origin
//! only, and arrives as `none` (see [`super`]'s module doc).

use crate::model::Scope;
use std::collections::{BTreeMap, BTreeSet};

use crate::model::{EndpointItem, Slug};
use crate::store::{StoreError, Stores};

use super::Pack;
use super::convert;

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error("endpoint {0:?} does not exist")]
    EndpointNotFound(String),
    #[error("{0}")]
    Store(String),
    #[error("{kind} {slug:?} does not exist")]
    Missing { kind: &'static str, slug: String },
    #[error("instance {0:?} is broken (its service was deleted); repair or remove it first")]
    BrokenInstance(String),
}

fn store_err(e: StoreError) -> ExportError {
    ExportError::Store(e.to_string())
}

/// Exports `slug`'s endpoint and everything it depends on. Items and manifests are in the
/// endpoint's own scope (store invariant), so nothing of another owner ends up in the pack.
pub async fn export_endpoint(
    stores: &Stores,
    scope: Scope,
    slug: &Slug,
) -> Result<Pack, ExportError> {
    let mut scripts = BTreeMap::new();
    let mut instance_slugs: BTreeSet<Slug> = BTreeSet::new();
    let mut tags: BTreeSet<String> = BTreeSet::new();
    let mut endpoints = BTreeMap::new();
    let mut command_slugs: BTreeSet<Slug> = BTreeSet::new();
    let mut queue = vec![slug.clone()];
    while let Some(next) = queue.pop() {
        if endpoints.contains_key(next.as_str()) {
            continue;
        }
        let endpoint = stores
            .endpoint()
            .get(scope, &next)
            .await
            .map_err(store_err)?
            .ok_or_else(|| ExportError::EndpointNotFound(next.as_str().to_owned()))?;
        let mut reached: Vec<Slug> = Vec::new();
        for item in &endpoint.items {
            match item {
                EndpointItem::Instance(i) => {
                    instance_slugs.insert(i.clone());
                }
                EndpointItem::Endpoint(e) => reached.push(e.clone()),
                EndpointItem::Command(c) => {
                    command_slugs.insert(c.clone());
                }
                // A skill travels as a draft of its own, not in an endpoint's pack (Fáze 7).
                EndpointItem::Skill(_) => {}
                EndpointItem::Script(s) => {
                    let tagged = stores
                        .script()
                        .get(scope, s)
                        .await
                        .map_err(store_err)?
                        .ok_or_else(|| ExportError::Missing {
                            kind: "script",
                            slug: s.as_str().to_owned(),
                        })?;
                    instance_slugs.extend(tagged.script.instances.iter().cloned());
                    reached.extend(tagged.script.endpoints.iter().cloned());
                    command_slugs.extend(tagged.script.commands.iter().cloned());
                    let packed = convert::script_to_pack(&tagged.script, &tagged.tags);
                    tags.extend(packed.tags.iter().cloned());
                    scripts.insert(s.as_str().to_owned(), packed);
                }
            }
        }
        for e in reached {
            if stores.endpoint().scope_of(&e).await.map_err(store_err)? == Some(scope) {
                queue.push(e);
            }
        }
        endpoints.insert(
            endpoint.slug.as_str().to_owned(),
            convert::endpoint_to_pack(&endpoint),
        );
    }

    let mut commands = BTreeMap::new();
    for c in &command_slugs {
        let def = stores
            .command()
            .get(scope, c)
            .await
            .map_err(store_err)?
            .ok_or_else(|| ExportError::Missing {
                kind: "command",
                slug: c.as_str().to_owned(),
            })?;
        for i in crate::model::setup::setup_instances(&def.setup) {
            if let Ok(i) = i.parse() {
                instance_slugs.insert(i);
            }
        }
        commands.insert(c.as_str().to_owned(), convert::command_to_pack(&def));
    }

    let mut instances = BTreeMap::new();
    let mut services = BTreeMap::new();
    let mut api_calls = BTreeMap::new();
    for i in &instance_slugs {
        let row = stores
            .instance()
            .get_row(scope, i)
            .await
            .map_err(store_err)?
            .ok_or_else(|| ExportError::Missing {
                kind: "instance",
                slug: i.as_str().to_owned(),
            })?;
        let (Some(service_ref), Some(packed), Some(service_slug_ref)) = (
            row.service,
            convert::instance_to_pack(&row.instance),
            row.instance.service_slug.as_ref(),
        ) else {
            return Err(ExportError::BrokenInstance(i.as_str().to_owned()));
        };
        instances.insert(i.as_str().to_owned(), packed);
        let service_slug = service_slug_ref.as_str().to_owned();
        if services.contains_key(&service_slug) {
            continue;
        }
        let service = stores
            .service()
            .get_by_slug(service_ref.scope, service_slug_ref)
            .await
            .map_err(store_err)?
            .ok_or_else(|| ExportError::Missing {
                kind: "service",
                slug: service_slug.clone(),
            })?;
        services.insert(service_slug, convert::service_to_pack(&service));
        for call in stores
            .api_call()
            .list_for_service(service_ref.id)
            .await
            .map_err(store_err)?
        {
            let tagged = stores
                .api_call()
                .get(service_ref.scope, &call.service_slug, &call.slug)
                .await
                .map_err(store_err)?;
            let call_tags = tagged.map(|t| t.tags).unwrap_or_default();
            let packed = convert::api_call_to_pack(&call, &call_tags);
            tags.extend(packed.tags.iter().cloned());
            api_calls.insert(call.slug.as_str().to_owned(), packed);
        }
    }

    Ok(Pack {
        version: super::PACK_VERSION,
        services,
        api_calls,
        instances,
        scripts,
        commands,
        endpoints,
        // An endpoint's pack carries no agents or skills (Fáze 7: they travel as drafts).
        skills: Default::default(),
        agents: Default::default(),
        tags,
    })
}
