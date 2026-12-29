//! Resolving the `{kind}/{key}` of `PUT /api/object_tags/{kind}/{key}` (issue #53) to the object's
//! scope and its **stored** key — the object must be one the caller can read, else `404`, exactly
//! like a missing one.
//!
//! | kind | path key | stored key |
//! |---|---|---|
//! | definitions, hooks, schedules | slug | slug |
//! | `runner`, `token` | id | the canonical uuid (lowercase, hyphenated) |
//! | `plugin` | name of an **installed** plugin | name |
//! | `var` | `space:NAME` or `personal:NAME` (the caller's own) | [`var_key`]: `space:NAME` / `user:<owner uuid>:NAME` |
//!
//! A variable is addressed exactly as the vars API addresses it (`/api/vars/{name}?scope=`): a
//! personal one is always the caller's own, so nobody — `admin` included — can reach another
//! user's.

use uuid::Uuid;

use crate::authz;
use crate::model::{Scope, Slug, TagKind, var_key};
use crate::server::state::AppState;

use super::access::{self, Kind};
use super::{ApiError, Caller};

pub(super) fn not_found(kind: TagKind, key: &str) -> ApiError {
    ApiError::NotFound(format!("{kind} {key:?} not found"))
}

/// The definition kinds `access` already resolves (drafts of space objects included).
fn access_kind(kind: TagKind) -> Option<Kind> {
    Some(match kind {
        TagKind::Service => Kind::Service,
        TagKind::ApiCall => Kind::ApiCall,
        TagKind::Instance => Kind::Instance,
        TagKind::Authorization => Kind::Authorization,
        TagKind::ExternalApp => Kind::ExternalApp,
        TagKind::Script => Kind::Script,
        TagKind::Command => Kind::Command,
        TagKind::Agent => Kind::Agent,
        TagKind::Skill => Kind::Skill,
        TagKind::Endpoint => Kind::Endpoint,
        TagKind::Hook
        | TagKind::Schedule
        | TagKind::Runner
        | TagKind::Token
        | TagKind::Plugin
        | TagKind::Var => return None,
    })
}

/// The scope and the stored key of the object `(kind, key)`, if `caller` may read it.
pub(super) async fn resolve(
    state: &AppState,
    caller: &Caller,
    kind: TagKind,
    key: &str,
) -> Result<(Scope, String), ApiError> {
    if let Some(k) = access_kind(kind) {
        let scope = access::readable(state, caller, k, key).await?;
        return Ok((scope, key.to_owned()));
    }
    let missing = || not_found(kind, key);
    let stores = state.stores();
    match kind {
        TagKind::Hook => super::hooks::readable(state, caller, key)
            .await
            .map(|_| (Scope::Space, key.to_owned())),
        TagKind::Schedule => super::schedules::readable(state, caller, key)
            .await
            .map(|_| (Scope::Space, key.to_owned())),
        TagKind::Runner => {
            let id: Uuid = key.parse().map_err(|_| missing())?;
            let runner = stores
                .runner()
                .get(id)
                .await
                .map_err(ApiError::from_store)?
                .ok_or_else(missing)?;
            authz::can_read_runner(&caller.principal, &runner.scope).map_err(|_| missing())?;
            Ok((runner.scope, id.to_string()))
        }
        // A token is read only by its owner, a space token only by `admin` (`api::tokens`).
        TagKind::Token => {
            let id: Uuid = key.parse().map_err(|_| missing())?;
            let token = stores
                .service_token()
                .get_by_id(id)
                .await
                .map_err(ApiError::from_store)?
                .ok_or_else(missing)?;
            let scope = Scope::from_owner(token.owner_id);
            let readable = match scope {
                Scope::Space => caller.principal.is_admin(),
                Scope::User(owner) => caller.principal.user_id() == Some(owner),
            };
            if readable {
                Ok((scope, id.to_string()))
            } else {
                Err(missing())
            }
        }
        // Every member reads the plugin list; only an installed plugin is an object to tag.
        TagKind::Plugin => {
            authz::can_read_plugins(&caller.principal).map_err(|_| missing())?;
            let slug: Slug = key.parse().map_err(|_| missing())?;
            stores
                .plugin()
                .get(&slug)
                .await
                .map_err(ApiError::from_store)?
                .ok_or_else(missing)?;
            Ok((Scope::Space, key.to_owned()))
        }
        TagKind::Var => {
            let (scope, name) = match key.split_once(':') {
                Some(("space", name)) => (Scope::Space, name),
                Some(("personal", name)) => {
                    (caller.principal.personal_scope().ok_or_else(missing)?, name)
                }
                _ => return Err(missing()),
            };
            authz::can_read_vars(&caller.principal, &scope).map_err(|_| missing())?;
            let exists = stores
                .var()
                .list(scope)
                .await
                .map_err(ApiError::from_store)?
                .iter()
                .any(|v| v.name == name);
            if exists {
                Ok((scope, var_key(&scope, name)))
            } else {
                Err(missing())
            }
        }
        _ => Err(missing()),
    }
}
