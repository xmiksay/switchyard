//! Plans one instance: I5 (the instance's human-set `bound_origin` must be its service's origin),
//! the scope rules once more over the rows actually loaded (defence in depth against rows written
//! around the store — "the space never calls anything personal"), the authorization's shape, and
//! its methods: every api_call of its service whose `access` is within the endpoint's write
//! ceiling (R2d/T6 — a method above it is not a tool, and a script under this endpoint cannot call it
//! either).
//!
//! A broken instance (its service was deleted, roadmap 2b) plans as `None`: no methods, no tools,
//! and `runtime::dispatch` answers a script's call to it with `service_deleted`.

use std::collections::BTreeMap;

use crate::authz::scope_rules::{self, Reference};
use crate::model::{Access, AuthorizationKind, Origin, Scope, Slug};
use crate::store::{Conn, Stores};

use super::ResolveError;
use super::compile::compile_api_call;
use super::plan::{PlannedAuth, PlannedInstance};

fn store_err(e: crate::store::StoreError) -> ResolveError {
    ResolveError::Store(e.to_string())
}

fn rule(instance: &Slug, e: scope_rules::ScopeRuleError) -> ResolveError {
    ResolveError::ScopeRule {
        instance: instance.as_str().to_owned(),
        message: e.to_string(),
    }
}

/// Plans instance `slug` as seen from an object in `referrer` (the endpoint or a script — always
/// the same scope as the instance itself). `None`: the instance is broken.
pub(super) async fn plan_instance<C: Conn>(
    stores: &Stores<C>,
    referrer: Scope,
    referrer_kind: &'static str,
    slug: &Slug,
    write_ceiling: Access,
) -> Result<Option<PlannedInstance>, ResolveError> {
    let not_found = || ResolveError::InstanceNotFound {
        instance: slug.as_str().to_owned(),
    };
    let instances = stores.instance();
    let row = match instances.scope_of(slug).await.map_err(store_err)? {
        Some(scope) => {
            scope_rules::check(
                Reference::SameScope(referrer_kind, "instance"),
                referrer,
                scope,
            )
            .map_err(|e| rule(slug, e))?;
            instances
                .get_row(scope, slug)
                .await
                .map_err(store_err)?
                .ok_or_else(not_found)?
        }
        None => return Err(not_found()),
    };
    let instance = row.instance;
    let (Some(service_ref), Some(service_slug)) = (row.service, &instance.service_slug) else {
        return Ok(None);
    };
    scope_rules::check(
        Reference::InstanceService,
        instance.scope,
        service_ref.scope,
    )
    .map_err(|e| rule(slug, e))?;

    let service = stores
        .service()
        .get_by_slug(service_ref.scope, service_slug)
        .await
        .map_err(store_err)?
        .ok_or_else(not_found)?;
    let origin = Origin::of(&service.base_url).map_err(|e| {
        ResolveError::Store(format!(
            "service {:?} base_url has an opaque origin: {e}",
            service.slug.as_str()
        ))
    })?;
    if instance.bound_origin != origin {
        return Err(ResolveError::InstanceOriginMismatch {
            instance: slug.as_str().to_owned(),
            bound_origin: instance.bound_origin.to_string(),
            service_origin: origin.to_string(),
        });
    }

    let auth = match row.authorization_id {
        None => PlannedAuth::None,
        Some(id) => {
            let stored = stores
                .authorization()
                .get_by_id(id)
                .await
                .map_err(store_err)?
                .ok_or_else(not_found)?;
            let authorization = stored.authorization;
            scope_rules::check(
                Reference::InstanceAuthorization,
                instance.scope,
                authorization.scope,
            )
            .map_err(|e| rule(slug, e))?;
            match authorization.kind {
                AuthorizationKind::Token => PlannedAuth::Token {
                    authorization: authorization.slug,
                    id,
                },
                AuthorizationKind::App { app } => {
                    let app_id = stored.app_id.ok_or_else(not_found)?;
                    let app_scope = stores
                        .external_app()
                        .get_by_id(app_id)
                        .await
                        .map_err(store_err)?
                        .ok_or_else(not_found)?
                        .scope;
                    scope_rules::check(Reference::AuthorizationApp, authorization.scope, app_scope)
                        .map_err(|e| rule(slug, e))?;
                    PlannedAuth::App {
                        authorization: authorization.slug,
                        id,
                        app,
                        app_id,
                        scopes: instance.scopes.clone(),
                    }
                }
                AuthorizationKind::Delegated(flow) => PlannedAuth::Delegated {
                    authorization: authorization.slug,
                    id,
                    flow,
                    scopes: instance.scopes.clone(),
                    audience: instance.audience.clone(),
                },
            }
        }
    };

    let mut methods = BTreeMap::new();
    for api_call in stores
        .api_call()
        .list_for_service(service_ref.id)
        .await
        .map_err(store_err)?
    {
        if api_call.access > write_ceiling {
            continue;
        }
        let planned = compile_api_call(&service, &api_call)?;
        methods.insert(api_call.slug.clone(), planned);
    }

    Ok(Some(PlannedInstance {
        slug: instance.slug,
        scope: instance.scope,
        service,
        origin,
        auth,
        methods,
    }))
}
