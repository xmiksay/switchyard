//! The checks an import makes before it writes anything (split from `import.rs`, line cap): no
//! pack slug held by another scope, and no human-made binding moved (I5).

use crate::model::{Origin, Scope};
use crate::store::{Stores, slug_taken};

use super::Pack;
use super::convert;
use super::import::{ImportError, instance_model};

/// I5: the instance↔origin binding of an instance with an authorization is a human's decision,
/// so a pack may neither move such an instance to another service or origin nor change the origin
/// of a service one is bound over (in any scope — a space service backs personal instances too).
/// Checked up front, so a dry run reports the same refusal.
pub(super) async fn ensure_bindings_kept(
    stores: &Stores,
    pack: &Pack,
    scope: Scope,
) -> Result<(), ImportError> {
    for (slug_str, instance) in &pack.instances {
        let slug = convert::parse_slug(slug_str)?;
        let Some(row) = stores.instance().get(scope, &slug).await? else {
            continue;
        };
        if row.authorization.is_none() {
            continue;
        }
        let model = instance_model(stores, pack, scope, slug_str, instance).await?;
        if model.service_slug != row.service_slug || model.bound_origin != row.bound_origin {
            return Err(ImportError::Store(format!(
                "instance {slug_str:?} has an authorization bound to {}; a pack cannot change \
                 its service or origin — unbind it first",
                row.bound_origin
            )));
        }
    }
    for (slug_str, svc) in &pack.services {
        let slug = convert::parse_slug(slug_str)?;
        let Some(row) = stores.service().get_by_slug(scope, &slug).await? else {
            continue;
        };
        let new_origin = convert::parse_url(&svc.base_url)
            .ok()
            .and_then(|u| Origin::of(&u).ok());
        if new_origin == Origin::of(&row.base_url).ok() {
            continue;
        }
        if stores.instance().authorized_over_service(&slug).await? > 0 {
            return Err(ImportError::Store(format!(
                "service {slug_str:?}: an instance with an authorization is bound to its origin; \
                 a pack cannot change that origin — unbind it first"
            )));
        }
    }
    Ok(())
}

/// Refuses the import when any pack slug already lives in a scope other than `scope` — the
/// same `slug_taken` conflict `*Store::create` would raise midway through a real import.
pub(super) async fn ensure_slugs_free(
    stores: &Stores,
    pack: &Pack,
    scope: Scope,
) -> Result<(), ImportError> {
    let elsewhere = |held: Option<Scope>| held.is_some_and(|h| h != scope);
    for slug_str in pack.services.keys() {
        let slug = convert::parse_slug(slug_str)?;
        if elsewhere(stores.service().scope_of(&slug).await?) {
            return Err(slug_taken("service", &slug).into());
        }
    }
    for slug_str in pack.api_calls.keys() {
        let slug = convert::parse_slug(slug_str)?;
        if elsewhere(stores.api_call().scope_of(&slug).await?) {
            return Err(slug_taken("api_call", &slug).into());
        }
    }
    for slug_str in pack.instances.keys() {
        let slug = convert::parse_slug(slug_str)?;
        if elsewhere(stores.instance().scope_of(&slug).await?) {
            return Err(slug_taken("instance", &slug).into());
        }
    }
    for slug_str in pack.commands.keys() {
        let slug = convert::parse_slug(slug_str)?;
        if elsewhere(stores.command().scope_of(&slug).await?) {
            return Err(slug_taken("command", &slug).into());
        }
    }
    for slug_str in pack.scripts.keys() {
        let slug = convert::parse_slug(slug_str)?;
        if elsewhere(stores.script().scope_of(&slug).await?) {
            return Err(slug_taken("script", &slug).into());
        }
    }
    for slug_str in pack.endpoints.keys() {
        let slug = convert::parse_slug(slug_str)?;
        if elsewhere(stores.endpoint().scope_of(&slug).await?) {
            return Err(slug_taken("endpoint", &slug).into());
        }
    }
    Ok(())
}
