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
//! - **Script state** a person browses ([`can_read_state`], issue #81): the space's every
//!   member reads and `admin` writes; a personal partition is its owner's alone (no `admin`
//!   read); a draft layer is its draft's author's and `admin`'s alone, to read and to write.
//! - **The expiry report and the Errors section** ([`lists_expiry`], [`lists_errors`]) are
//!   to-do lists: the caller's own personal items and the space's to `admin`, never another
//!   user's; failed runs ([`lists_error_runs`]) the space's and the caller's own, narrowed by
//!   the run log's visibility.
//! - **The CLI** (no user) may do everything: it already holds the database and every key.
//!
//! The account gate (`member`, `disabled_at`, snapshot TTL) is not here: it runs before a
//! [`Principal`] exists at all (`server::principal::load_principal`).

mod agents;
pub mod drafts;
mod errors;
mod expiry;
mod memory;
mod perms;
mod plugins;
mod runners;
pub mod scope_rules;
mod state;
mod tags;
mod triggers;
mod vars;

pub use agents::{
    can_read_agent_run, can_read_agent_session, can_start_agent, can_write_agent_session,
};
pub use drafts::{
    Approver, can_apply, can_approve, can_discard, can_run_draft, can_write_credentials,
    can_write_external_app, draft_call, may_run_unapproved_application, may_run_unapproved_command,
    may_test_command,
};
pub use errors::{ErrorTriggers, error_triggers, lists_error_runs, lists_errors};
pub use expiry::lists_expiry;
pub use memory::{can_read_agent_memory, can_read_memory_layer, can_write_agent_memory};
pub use perms::{Perms, Role};
pub use plugins::{can_manage_plugins, can_read_plugins};
pub use runners::{can_manage_runner, can_read_runner, sees_token_prefix};
pub use state::{StateRealm, can_read_state, can_write_state};
pub use tags::{TagRule, can_manage_tags, can_tag};
pub use triggers::{can_manage_trigger, can_read_trigger};
pub use vars::{can_read_vars, can_write_vars};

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

/// Who stands behind a [`Principal`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subject {
    /// The trusted local operator: it already holds the database and every key.
    Cli,
    User(Uuid),
    /// A space system token (identity §2): no person, no permission snapshot, no delegation —
    /// exactly the space endpoints it was issued for.
    SpaceToken(Uuid),
    /// A space hook or schedule firing (Fáze 3): no person, no rights of its own — it starts
    /// only its approved script, which runs on its approval (definer rights).
    SpaceTrigger(Uuid),
    /// A space agent's run token (Fáze 7; the id is the agent run's): no person — exactly the
    /// space endpoints of the approved agent, called (definer rights). A personal agent's token
    /// is its owner (`User`) narrowed to the agent's endpoints.
    RunToken(Uuid),
}

/// An authenticated caller as authorization sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Principal {
    pub subject: Subject,
    pub perms: Arc<Perms>,
    /// A token's endpoint restriction; `All` for every other credential.
    pub endpoint_grants: EndpointGrants,
}

impl Principal {
    pub fn cli() -> Self {
        Self {
            subject: Subject::Cli,
            perms: Arc::new(Perms::default()),
            endpoint_grants: EndpointGrants::All,
        }
    }

    pub fn user(user_id: Uuid, perms: Arc<Perms>, endpoint_grants: EndpointGrants) -> Self {
        Self {
            subject: Subject::User(user_id),
            perms,
            endpoint_grants,
        }
    }

    /// A space system token reaching exactly `endpoints` (all of them space endpoints).
    pub fn space_token(token_id: Uuid, endpoints: BTreeSet<Slug>) -> Self {
        Self {
            subject: Subject::SpaceToken(token_id),
            perms: Arc::new(Perms::default()),
            endpoint_grants: EndpointGrants::Only(endpoints),
        }
    }

    /// A space agent's run token: its endpoints, called, nothing else.
    pub fn run_token(run: Uuid, endpoints: BTreeSet<Slug>) -> Self {
        Self {
            subject: Subject::RunToken(run),
            perms: Arc::new(Perms::default()),
            endpoint_grants: EndpointGrants::Only(endpoints),
        }
    }

    /// A space trigger's run identity: no rights, no endpoint, no delegation.
    pub fn space_trigger(trigger_id: Uuid) -> Self {
        Self {
            subject: Subject::SpaceTrigger(trigger_id),
            perms: Arc::new(Perms::default()),
            endpoint_grants: EndpointGrants::Only(BTreeSet::new()),
        }
    }

    /// The person behind the caller; `None` for the CLI, a space token and a space trigger.
    pub fn user_id(&self) -> Option<Uuid> {
        match self.subject {
            Subject::User(id) => Some(id),
            Subject::Cli
            | Subject::SpaceToken(_)
            | Subject::SpaceTrigger(_)
            | Subject::RunToken(_) => None,
        }
    }

    /// The space token behind the caller, if it is one.
    pub fn space_token_id(&self) -> Option<Uuid> {
        match self.subject {
            Subject::SpaceToken(id) => Some(id),
            Subject::Cli | Subject::User(_) | Subject::SpaceTrigger(_) | Subject::RunToken(_) => {
                None
            }
        }
    }

    pub fn is_cli(&self) -> bool {
        self.subject == Subject::Cli
    }

    pub fn is_admin(&self) -> bool {
        self.is_cli() || self.perms.has(Role::Admin)
    }

    fn owns(&self, scope: &Scope) -> bool {
        matches!((scope, self.user_id()), (Scope::User(o), Some(me)) if *o == me)
    }

    /// The personal scope of this caller; `None` for the CLI and a space token, which have none.
    pub fn personal_scope(&self) -> Option<Scope> {
        self.user_id().map(Scope::User)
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
    if let Subject::SpaceTrigger(_) = caller.subject {
        // Starts its script and nothing else; that script's manifest is definer rights.
        return Err(Denied::NotFound);
    }
    if let Subject::SpaceToken(_) | Subject::RunToken(_) = caller.subject {
        // Its grant list is its whole authority: a space endpoint it names, called — never
        // reviewed, never anything personal.
        return match (endpoint.scope, verb) {
            (Scope::Space, Verb::Call) => Ok(()),
            _ => Err(Denied::NotFound),
        };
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

/// Whether the person behind `who` may call space endpoint `slug` by their own claims — what a
/// personal endpoint or script reaching a space endpoint is checked against on every call
/// (roadmap 2d, R2d/O1/O2), whatever endpoint restriction the credential they came with carries (it
/// already admitted them to the personal endpoint). A space token has no person: never.
pub fn owner_may_call(who: &Principal, slug: &Slug) -> bool {
    match who.subject {
        Subject::Cli => true,
        Subject::SpaceToken(_) | Subject::SpaceTrigger(_) | Subject::RunToken(_) => false,
        Subject::User(_) => {
            let p = &who.perms;
            p.has(Role::Admin) || p.has(Role::Approver) || p.endpoint_call(slug)
        }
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
    /// The space token that started it, if one did.
    pub initiator_token: Option<Uuid>,
    pub endpoint_slug: Option<&'a Slug>,
    /// The space endpoints of every ancestor run (roadmap 2d, R2d/O3): a nested or `endpoint()`
    /// child run is also its parents' log, so their reviewers read it too.
    pub ancestor_endpoints: &'a [Slug],
    /// The space trigger whose tree the run belongs to (no person started it, Fáze 3): its
    /// `hook.<slug>.review` / `schedule.<slug>.review` holders read it.
    pub trigger: Option<(crate::model::TriggerKind, &'a Slug)>,
    /// The agent whose run tree the run belongs to, with that agent's scope (`runs.agent_slug`,
    /// `runs.agent_owner_id`, Fáze 7): [`can_read_agent_run`] decides it, never the initiator.
    pub agent: Option<(&'a Scope, &'a Slug)>,
    /// One of a session's own runs (`runs.session_id`, Fáze 8): its writers read it too.
    pub session: bool,
    /// A test run (`runs.channel = test`): its initiator reads it even in an agent's tree — the
    /// answer the test would have given had it ended within `wait_s` (Fáze 12).
    pub test: bool,
}

/// The initiator, the owner of a personal run, `admin`, and — for a space run made through an
/// endpoint — the holder of that endpoint's `review` or of any ancestor run's endpoint's (R2d/O3:
/// a child run's log flows up to its parents, never down). A space token reads only the runs it
/// started. A run of an agent's tree is read by [`can_read_agent_run`]'s holders instead of its
/// initiator (Fáze 7), a session's own run also by [`can_write_agent_session`]'s (Fáze 8); only a
/// oneshot agent test run is also its initiator's (Fáze 12: `agent.test` may answer `pending`).
pub fn can_read_run(caller: &Principal, run: RunRef<'_>) -> bool {
    if caller.is_admin() {
        return true;
    }
    match run.agent {
        Some((scope, slug)) if can_read_agent_run(caller, scope, slug) => return true,
        Some((scope, slug)) if run.session && can_write_agent_session(caller, scope, slug) => {
            return true;
        }
        // A oneshot agent test answers `pending` past `wait_s`; its tester reads the result.
        Some(_)
            if run.test
                && !run.session
                && caller.user_id().is_some()
                && run.initiator == caller.user_id() =>
        {
            return true;
        }
        Some(_) => {}
        None if caller.user_id().is_some() && run.initiator == caller.user_id() => return true,
        None => {}
    }
    if let Some(token) = caller.space_token_id() {
        return run.initiator_token == Some(token);
    }
    match run.scope {
        Scope::User(_) => caller.owns(run.scope),
        Scope::Space => {
            run.trigger
                .is_some_and(|(kind, slug)| caller.perms.trigger_review(kind, slug))
                || run
                    .endpoint_slug
                    .into_iter()
                    .chain(run.ancestor_endpoints)
                    .any(|slug| caller.perms.endpoint_review(slug))
        }
    }
}

#[cfg(test)]
mod tests;
