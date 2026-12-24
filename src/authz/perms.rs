//! The IdP permission claim (design §3, identity §7): an array of strings, matched exactly.
//! Anything not recognised — wrong case, stray whitespace, a wildcard, an extra segment, a slug
//! that fails [`Slug`] validation — grants nothing and is otherwise ignored, so an IdP adding
//! unrelated app roles never breaks a login.

use std::collections::BTreeSet;
use std::str::FromStr;

use serde::Serialize;

use crate::model::Slug;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// May sign in, read space definitions, own a personal space.
    Member,
    /// Proposes space drafts (2c). Until then: read only.
    Editor,
    /// Calls anything in the space; approves (2c). Reads runs only with explicit `review`.
    Approver,
    /// Everything in the space, including credentials; reads (never writes) personal metadata.
    Admin,
}

impl Role {
    fn from_claim(s: &str) -> Option<Self> {
        match s {
            "member" => Some(Role::Member),
            "editor" => Some(Role::Editor),
            "approver" => Some(Role::Approver),
            "admin" => Some(Role::Admin),
            _ => None,
        }
    }
}

/// A parsed permission snapshot. `raw` keeps the claim exactly as the IdP (or the local user
/// row) sent it, because that is what `users.permissions` stores and `/api/me` shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Perms {
    roles: BTreeSet<Role>,
    endpoint_call: BTreeSet<Slug>,
    endpoint_review: BTreeSet<Slug>,
    agent_call: BTreeSet<Slug>,
    agent_read: BTreeSet<Slug>,
    agent_write: BTreeSet<Slug>,
    raw: Vec<String>,
}

impl Perms {
    pub fn parse(claim: &[String]) -> Perms {
        let mut perms = Perms {
            raw: claim.to_vec(),
            ..Perms::default()
        };
        for value in claim {
            if let Some(role) = Role::from_claim(value) {
                perms.roles.insert(role);
                continue;
            }
            let parts: Vec<&str> = value.split('.').collect();
            let [family, slug, verb] = parts.as_slice() else {
                continue;
            };
            let Ok(slug) = Slug::from_str(slug) else {
                continue;
            };
            let set = match (*family, *verb) {
                ("endpoint", "call") => &mut perms.endpoint_call,
                ("endpoint", "review") => &mut perms.endpoint_review,
                ("agent", "call") => &mut perms.agent_call,
                ("agent", "read") => &mut perms.agent_read,
                ("agent", "write") => &mut perms.agent_write,
                _ => continue,
            };
            set.insert(slug);
        }
        perms
    }

    pub fn has(&self, role: Role) -> bool {
        self.roles.contains(&role)
    }

    pub fn roles(&self) -> &BTreeSet<Role> {
        &self.roles
    }

    pub fn endpoint_call(&self, slug: &Slug) -> bool {
        self.endpoint_call.contains(slug)
    }

    pub fn endpoint_review(&self, slug: &Slug) -> bool {
        self.endpoint_review.contains(slug)
    }

    /// Every endpoint this snapshot may review — what the run list filters space runs by.
    pub fn reviewable_endpoints(&self) -> &BTreeSet<Slug> {
        &self.endpoint_review
    }

    /// Parsed and kept for Fáze 7; nothing checks them yet.
    pub fn agent_call(&self, slug: &Slug) -> bool {
        self.agent_call.contains(slug)
    }

    pub fn agent_read(&self, slug: &Slug) -> bool {
        self.agent_read.contains(slug)
    }

    pub fn agent_write(&self, slug: &Slug) -> bool {
        self.agent_write.contains(slug)
    }

    pub fn raw(&self) -> &[String] {
        &self.raw
    }
}
