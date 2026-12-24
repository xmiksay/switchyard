//! Cross-scope reference rules (design §2, identity §1, §3; roadmap 2b). Pure, so the whole
//! matrix is unit-tested here; `store` applies it on every write and `resolve` again on the rows
//! it loads (defence in depth against rows written around the store).
//!
//! - **The space never uses anything personal.** A space instance names a space service and a
//!   space authorization (or none); a space endpoint or script lists only space instances and
//!   scripts.
//! - **A personal instance uses only its owner's authorizations** (or none) — never a space one,
//!   so a user never borrows the space's application identity. Its service may be a space one
//!   (identity §1, path 3).
//! - **An authorization uses an external app of its own scope.** `delegated` uses the built-in
//!   `login` app; `federated` client auth is a space-only setting (the schema enforces that).
//! - Endpoint items and a script's instance manifest stay in their own scope; personal → space
//!   calls go through endpoints (roadmap 2d): a personal endpoint may nest, and a personal script
//!   may `endpoint()`, a space endpoint — checked on the owner's `call` every time — never the
//!   other way round.

use crate::model::Scope;

/// Why a reference is refused. A reference into *another user's* personal scope is never one of
/// these: the store reports it as not found, exactly like a missing object.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ScopeRuleError {
    #[error("a space {what} cannot use a personal {target}")]
    SpaceUsesPersonal {
        what: &'static str,
        target: &'static str,
    },
    #[error("a personal instance cannot use a space authorization (use one of your own)")]
    PersonalUsesSpaceAuthorization,
    #[error("a personal {what} cannot use a space {target}")]
    PersonalUsesSpace {
        what: &'static str,
        target: &'static str,
    },
    #[error("{target} belongs to another scope")]
    ForeignScope { target: &'static str },
}

/// What may reference what. `referrer` is the object being written, `target` the one it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reference {
    /// instance → service
    InstanceService,
    /// instance → authorization
    InstanceAuthorization,
    /// authorization → external app
    AuthorizationApp,
    /// endpoint → instance / script item, script → manifest instance
    SameScope(&'static str, &'static str),
    /// endpoint → nested endpoint, script → `endpoint()` manifest entry
    Endpoint(&'static str),
}

/// Checks one reference from an object in `referrer` to one in `target`.
pub fn check(kind: Reference, referrer: Scope, target: Scope) -> Result<(), ScopeRuleError> {
    if referrer == target {
        return Ok(());
    }
    match (kind, referrer, target) {
        (Reference::InstanceService, Scope::Space, Scope::User(_)) => {
            Err(ScopeRuleError::SpaceUsesPersonal {
                what: "instance",
                target: "service",
            })
        }
        // identity §1 path 3: a personal instance over a space service.
        (Reference::InstanceService, Scope::User(_), Scope::Space) => Ok(()),
        (Reference::InstanceAuthorization, Scope::Space, Scope::User(_)) => {
            Err(ScopeRuleError::SpaceUsesPersonal {
                what: "instance",
                target: "authorization",
            })
        }
        (Reference::InstanceAuthorization, Scope::User(_), Scope::Space) => {
            Err(ScopeRuleError::PersonalUsesSpaceAuthorization)
        }
        (Reference::AuthorizationApp, Scope::Space, Scope::User(_)) => {
            Err(ScopeRuleError::SpaceUsesPersonal {
                what: "authorization",
                target: "external app",
            })
        }
        (Reference::AuthorizationApp, Scope::User(_), Scope::Space) => {
            Err(ScopeRuleError::PersonalUsesSpace {
                what: "authorization",
                target: "external app",
            })
        }
        (Reference::SameScope(what, target), Scope::Space, Scope::User(_)) => {
            Err(ScopeRuleError::SpaceUsesPersonal { what, target })
        }
        (Reference::SameScope(what, target), Scope::User(_), Scope::Space) => {
            Err(ScopeRuleError::PersonalUsesSpace { what, target })
        }
        (Reference::Endpoint(what), Scope::Space, Scope::User(_)) => {
            Err(ScopeRuleError::SpaceUsesPersonal {
                what,
                target: "endpoint",
            })
        }
        (Reference::Endpoint(_), Scope::User(_), Scope::Space) => Ok(()),
        // Two different users: never visible to each other.
        (Reference::InstanceService, _, _) => {
            Err(ScopeRuleError::ForeignScope { target: "service" })
        }
        (Reference::InstanceAuthorization, _, _) => Err(ScopeRuleError::ForeignScope {
            target: "authorization",
        }),
        (Reference::AuthorizationApp, _, _) => Err(ScopeRuleError::ForeignScope {
            target: "external app",
        }),
        (Reference::SameScope(_, target), _, _) => Err(ScopeRuleError::ForeignScope { target }),
        (Reference::Endpoint(_), _, _) => Err(ScopeRuleError::ForeignScope { target: "endpoint" }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    const ITEM: Reference = Reference::SameScope("endpoint", "instance");
    const NESTED: Reference = Reference::Endpoint("endpoint");

    #[test]
    fn the_matrix() {
        let a = Scope::User(Uuid::from_u128(1));
        let b = Scope::User(Uuid::from_u128(2));
        let s = Scope::Space;
        use Reference::*;
        // (reference, referrer, target, allowed)
        let cases = [
            (InstanceService, s, s, true),
            (InstanceService, s, a, false),
            (InstanceService, a, s, true),
            (InstanceService, a, a, true),
            (InstanceService, a, b, false),
            (InstanceAuthorization, s, s, true),
            (InstanceAuthorization, s, a, false),
            (InstanceAuthorization, a, s, false),
            (InstanceAuthorization, a, a, true),
            (InstanceAuthorization, a, b, false),
            (AuthorizationApp, s, s, true),
            (AuthorizationApp, s, a, false),
            (AuthorizationApp, a, s, false),
            (AuthorizationApp, a, a, true),
            (AuthorizationApp, a, b, false),
            (ITEM, s, s, true),
            (ITEM, s, a, false),
            (ITEM, a, s, false),
            (ITEM, a, a, true),
            (ITEM, a, b, false),
            (NESTED, s, s, true),
            (NESTED, s, a, false),
            (NESTED, a, s, true),
            (NESTED, a, a, true),
            (NESTED, a, b, false),
        ];
        for (kind, referrer, target, allowed) in cases {
            assert_eq!(
                check(kind, referrer, target).is_ok(),
                allowed,
                "{kind:?} {referrer:?} -> {target:?}"
            );
        }
    }

    #[test]
    fn a_personal_instance_over_a_space_authorization_names_the_rule() {
        let a = Scope::User(Uuid::from_u128(1));
        assert_eq!(
            check(Reference::InstanceAuthorization, a, Scope::Space),
            Err(ScopeRuleError::PersonalUsesSpaceAuthorization)
        );
    }
}
