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
    /// Every slug of one kind: the first held in another scope is the conflict.
    macro_rules! free {
        ($kind:literal, $keys:expr, $store:ident) => {
            for slug_str in $keys {
                let slug = convert::parse_slug(slug_str)?;
                if stores
                    .$store()
                    .scope_of(&slug)
                    .await?
                    .is_some_and(|held| held != scope)
                {
                    return Err(slug_taken($kind, &slug).into());
                }
            }
        };
    }
    free!("service", pack.services.keys(), service);
    free!("api_call", pack.api_calls.keys(), api_call);
    free!("instance", pack.instances.keys(), instance);
    free!("command", pack.commands.keys(), command);
    free!("script", pack.scripts.keys(), script);
    free!("endpoint", pack.endpoints.keys(), endpoint);
    free!("skill", pack.skills.keys(), skill);
    free!("agent", pack.agents.keys(), agent);
    Ok(())
}
