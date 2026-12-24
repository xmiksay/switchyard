//! Authorization: who may read, write, call and review what (identity §7, design §3). Pure —
//! no axum, no database — so the whole claim × scope matrix is unit-tested here.
//!
//! The rules, in one place:
//! - **Space objects:** every `member` reads them (drafts included). `editor` and `admin` write
//!   them — and a write only ever proposes a pending version (roadmap 2c); external apps,
//!   authorizations and credentials stay `admin`'s. `approver` (or `admin`) decides a change
//!   set, only through a signed-in session ([`drafts`]). Calling a space endpoint takes `admin`,
//!   `approver` or `endpoint.<slug>.call`; reviewing its runs takes `admin` or
//!   `endpoint.<slug>.review` — never `approver` alone.
//! - **Personal objects:** the owner does everything and claims never apply. `admin` may read
//!   another user's metadata and runs (never secrets, never write, never call); every other
//!   caller is told the object does not exist.
//! - **The CLI** (no user) may do everything: it already holds the database and every key.
//!
//! The account gate (`member`, `disabled_at`, snapshot TTL) is not here: it runs before a
//! [`Principal`] exists at all (`server::principal::load_principal`).

pub mod drafts;
mod perms;
pub mod scope_rules;

pub use drafts::{
    Approver, can_approve, can_discard, can_run_draft, can_write_credentials, draft_call,
    may_run_unapproved_application,
};
pub use perms::{Perms, Role};

use std::collections::BTreeSet;
use std::sync::Arc;

use uuid::Uuid;

use crate::model::{Scope, Slug};

/// Which endpoints a credential may reach.
///
/// Deliberately an enum rather than a `BTreeSet` where empty means "all": a token granted exactly
/// one endpoint has its grant rows cascaded away when that endpoint is deleted, and under the
/// empty-means-all reading it would silently widen to *every* endpoint. `Only(empty)` reaches
/// nothing, which is the safe reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EndpointGrants {
    All,
    Only(BTreeSet<Slug>),
}

impl EndpointGrants {
    pub fn allows(&self, slug: &Slug) -> bool {
        match self {
            Self::All => true,
            Self::Only(allowed) => allowed.contains(slug),
        }
    }
}

/// An authenticated caller as authorization sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Principal {
    /// `None` only for the CLI.
    pub user_id: Option<Uuid>,
    pub perms: Arc<Perms>,
    /// A service token's endpoint restriction; `All` for every other credential.
    pub endpoint_grants: EndpointGrants,
}

impl Principal {
    pub fn cli() -> Self {
        Self {
            user_id: None,
            perms: Arc::new(Perms::default()),
            endpoint_grants: EndpointGrants::All,
        }
    }

    pub fn user(user_id: Uuid, perms: Arc<Perms>, endpoint_grants: EndpointGrants) -> Self {
        Self {
            user_id: Some(user_id),
            perms,
            endpoint_grants,
        }
    }

    pub fn is_cli(&self) -> bool {
        self.user_id.is_none()
    }

    pub fn is_admin(&self) -> bool {
        self.is_cli() || self.perms.has(Role::Admin)
    }

    fn owns(&self, scope: &Scope) -> bool {
        matches!((scope, self.user_id), (Scope::User(o), Some(me)) if *o == me)
    }

    /// The personal scope of this caller; `None` for the CLI, which has none.
    pub fn personal_scope(&self) -> Option<Scope> {
        self.user_id.map(Scope::User)
    }
}

/// Why access was refused. `NotFound` is answered exactly like a missing object (design §9);
/// `Forbidden` only where the object's existence is no secret to this caller (a space object a
/// member can already read, but not write).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Denied {
    #[error("not found")]
    NotFound,
    #[error("forbidden")]
    Forbidden,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Call,
    Review,
}

#[derive(Debug, Clone, Copy)]
pub struct EndpointRef<'a> {
    pub slug: &'a Slug,
    pub scope: &'a Scope,
}

/// May `caller` call (or review the runs of) `endpoint`? `tool` is part of the contract for
/// 2d's per-tool ceiling and aliases; 2a grants per endpoint.
pub fn check(
    caller: &Principal,
    endpoint: EndpointRef<'_>,
    _tool: &str,
    verb: Verb,
) -> Result<(), Denied> {
    if caller.is_cli() {
        return Ok(());
    }
    if !caller.endpoint_grants.allows(endpoint.slug) {
        return Err(Denied::NotFound);
    }
    let p = &caller.perms;
    let allowed = match (endpoint.scope, verb) {
        (Scope::Space, Verb::Call) => {
            p.has(Role::Admin) || p.has(Role::Approver) || p.endpoint_call(endpoint.slug)
        }
        (Scope::Space, Verb::Review) => p.has(Role::Admin) || p.endpoint_review(endpoint.slug),
        (Scope::User(_), Verb::Call) => caller.owns(endpoint.scope),
        (Scope::User(_), Verb::Review) => caller.owns(endpoint.scope) || p.has(Role::Admin),
    };
    if allowed {
        Ok(())
    } else {
        Err(Denied::NotFound)
    }
}

/// Space: every member. Personal: the owner, and `admin` (metadata only — secrets never leave
/// the server through any read).
pub fn can_read(caller: &Principal, scope: &Scope) -> bool {
    match scope {
        _ if caller.is_cli() => true,
        Scope::Space => caller.perms.has(Role::Member),
        Scope::User(_) => caller.owns(scope) || caller.perms.has(Role::Admin),
    }
}

/// Space: `editor` or `admin` — the write proposes a draft (roadmap 2c). Personal: only the
/// owner — `admin` included in "everyone else", who is told the object does not exist.
pub fn can_write(caller: &Principal, scope: &Scope) -> Result<(), Denied> {
    match scope {
        _ if caller.is_cli() => Ok(()),
        Scope::Space if caller.perms.has(Role::Admin) || caller.perms.has(Role::Editor) => Ok(()),
        Scope::Space if caller.perms.has(Role::Member) => Err(Denied::Forbidden),
        Scope::Space => Err(Denied::NotFound),
        Scope::User(_) if caller.owns(scope) => Ok(()),
        Scope::User(_) => Err(Denied::NotFound),
    }
}

/// Test-running an approved definition executes it for real. Space: `approver` or `admin` (both
/// may call anything in the space). Personal: only the owner. A space object with a pending
/// version runs as a draft instead ([`can_run_draft`]).
pub fn can_test_run(caller: &Principal, scope: &Scope) -> Result<(), Denied> {
    match scope {
        _ if caller.is_cli() => Ok(()),
        Scope::Space if caller.perms.has(Role::Admin) || caller.perms.has(Role::Approver) => Ok(()),
        Scope::Space if caller.perms.has(Role::Member) => Err(Denied::Forbidden),
        Scope::Space => Err(Denied::NotFound),
        Scope::User(_) if caller.owns(scope) => Ok(()),
        Scope::User(_) => Err(Denied::NotFound),
    }
}

/// What a run's visibility depends on.
#[derive(Debug, Clone, Copy)]
pub struct RunRef<'a> {
    pub scope: &'a Scope,
    pub initiator: Option<Uuid>,
    pub endpoint_slug: Option<&'a Slug>,
}

/// The initiator, the owner of a personal run, `admin`, and — for a space run made through an
/// endpoint — the holder of that endpoint's `review`.
pub fn can_read_run(caller: &Principal, run: RunRef<'_>) -> bool {
    if caller.is_admin() {
        return true;
    }
    if caller.user_id.is_some() && run.initiator == caller.user_id {
        return true;
    }
    match run.scope {
        Scope::User(_) => caller.owns(run.scope),
        Scope::Space => run
            .endpoint_slug
            .is_some_and(|slug| caller.perms.endpoint_review(slug)),
    }
}

#[cfg(test)]
mod tests;
