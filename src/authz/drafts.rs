//! The 2c rules: who decides change sets, who runs drafts, and how a draft's calls to space
//! things are authorized (approvals.md, roadmap 2c).

use uuid::Uuid;

use super::{Denied, Principal, Role};
use crate::model::{Access, Scope, Slug};

/// Proof that a signed-in user may approve or reject a change set. Only [`can_approve`] makes
/// one (or `for_tests`), so `versioning` cannot be asked to approve by anyone else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Approver {
    user_id: Uuid,
}

impl Approver {
    pub fn user_id(&self) -> Uuid {
        self.user_id
    }

    #[doc(hidden)]
    pub fn for_tests(user_id: Uuid) -> Self {
        Self { user_id }
    }
}

/// `approver` or `admin`, as a person. The CLI has no user and never approves (design §2: "CLI
/// umí vše kromě schvalování"); the session-only rule is the route's (`server::api::changes`).
pub fn can_approve(caller: &Principal) -> Result<Approver, Denied> {
    let Some(user_id) = caller.user_id() else {
        return Err(Denied::Forbidden);
    };
    let p = &caller.perms;
    if p.has(Role::Approver) || p.has(Role::Admin) {
        Ok(Approver { user_id })
    } else if p.has(Role::Member) {
        Err(Denied::Forbidden)
    } else {
        Err(Denied::NotFound)
    }
}

/// "Save and approve" (Fáze H): approving one's own change as it is proposed, only while four
/// eyes are off (`SY_APPROVAL_FOUR_EYES=false`) and only for who may approve at all.
pub fn can_apply(caller: &Principal, four_eyes: bool) -> Result<Approver, Denied> {
    if four_eyes {
        return Err(Denied::Forbidden);
    }
    can_approve(caller)
}

/// Discarding a change set (drafts are shared, R2c/T11): anyone who may write or approve the space.
pub fn can_discard(caller: &Principal) -> Result<Uuid, Denied> {
    let Some(user_id) = caller.user_id() else {
        return Err(Denied::Forbidden);
    };
    let p = &caller.perms;
    if p.has(Role::Editor) || p.has(Role::Approver) || p.has(Role::Admin) {
        Ok(user_id)
    } else if p.has(Role::Member) {
        Err(Denied::Forbidden)
    } else {
        Err(Denied::NotFound)
    }
}

/// External apps, authorizations and any credential: space `admin` only (identity §7, R2c/T7);
/// personal: the owner.
pub fn can_write_credentials(caller: &Principal, scope: &Scope) -> Result<(), Denied> {
    match scope {
        Scope::Space if !caller.is_admin() && caller.perms.has(Role::Member) => {
            Err(Denied::Forbidden)
        }
        Scope::Space if !caller.is_admin() => Err(Denied::NotFound),
        _ => super::can_write(caller, scope),
    }
}

/// External apps are space-only (Fáze H) and `admin`'s: a personal one is refused outright,
/// whoever asks — there is nothing of the caller's to hide.
pub fn can_write_external_app(caller: &Principal, scope: &Scope) -> Result<(), Denied> {
    match scope {
        Scope::User(_) => Err(Denied::Forbidden),
        Scope::Space => can_write_credentials(caller, scope),
    }
}

/// A draft runs only for the author of its current version, with the author's own rights
/// (approvals.md). A CLI-authored draft (`None`) runs for nobody until someone edits it.
pub fn can_run_draft(caller: &Principal, author: Option<Uuid>) -> Result<(), Denied> {
    match (caller.user_id(), author) {
        (Some(me), Some(author)) if me == author => Ok(()),
        _ => Err(Denied::Forbidden),
    }
}

/// How far a draft may call an approved space instance, as its author (§4/B1): `approver` and
/// `admin` anything; otherwise the highest write ceiling among the approved endpoints that
/// contain the instance and that the author may `call`; `None`: not at all.
pub fn draft_call(caller: &Principal, containing: &[(Slug, Access)]) -> Option<Access> {
    let p = &caller.perms;
    if caller.is_cli() || p.has(Role::Approver) || p.has(Role::Admin) {
        return Some(Access::Write);
    }
    containing
        .iter()
        .filter(|(slug, _)| p.endpoint_call(slug))
        .map(|(_, ceiling)| *ceiling)
        .max()
}

/// R2c/O2 (roadmap 2c): an unapproved instance (it or its service differs from the approved state)
/// may run on an application authorization (`app`, space `token`) only for an author who could
/// approve the change anyway — `approver` or `admin`. Everyone else gets `delegated` / `none`.
pub fn may_run_unapproved_application(caller: &Principal) -> bool {
    caller.perms.has(Role::Approver) || caller.perms.has(Role::Admin)
}

/// Who may run a command that is not approved — a draft of it, or of a script calling it, or one
/// whose `env_from` instance is changed — before approval (Rozhodnutí 4/O2): the draft's author,
/// and only when they are an `approver` or `admin`, who could approve it anyway. An `editor` gets
/// the argv preview only.
pub fn may_run_unapproved_command(caller: &Principal) -> bool {
    caller.perms.has(Role::Approver) || caller.perms.has(Role::Admin)
}

/// Who may test-run an approved command directly (`POST /api/commands/{slug}/test`): it runs a
/// process on the server, so the roles that approve commands.
pub fn may_test_command(caller: &Principal) -> bool {
    caller.is_cli() || caller.perms.has(Role::Approver) || caller.perms.has(Role::Admin)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::authz::{EndpointGrants, Perms, can_write};

    fn p(claims: &[&str]) -> Principal {
        let claims: Vec<String> = claims.iter().map(|s| s.to_string()).collect();
        Principal::user(
            Uuid::new_v4(),
            Arc::new(Perms::parse(&claims)),
            EndpointGrants::All,
        )
    }

    fn slug(s: &str) -> Slug {
        s.parse().unwrap()
    }

    #[test]
    fn editor_writes_the_space_approver_does_not() {
        assert!(can_write(&p(&["member", "editor"]), &Scope::Space).is_ok());
        assert_eq!(
            can_write(&p(&["member", "approver"]), &Scope::Space),
            Err(Denied::Forbidden)
        );
        assert_eq!(
            can_write(&p(&["member"]), &Scope::Space),
            Err(Denied::Forbidden)
        );
    }

    #[test]
    fn credentials_and_authorizations_stay_admin() {
        assert_eq!(
            can_write_credentials(&p(&["member", "editor"]), &Scope::Space),
            Err(Denied::Forbidden)
        );
        assert!(can_write_credentials(&p(&["member", "admin"]), &Scope::Space).is_ok());
        let me = p(&["member"]);
        let mine = me.personal_scope().unwrap();
        assert!(can_write_credentials(&me, &mine).is_ok());
    }

    #[test]
    fn apply_needs_an_approver_and_no_four_eyes() {
        assert!(can_apply(&p(&["member", "editor", "approver"]), false).is_ok());
        assert!(can_apply(&p(&["member", "admin"]), false).is_ok());
        assert_eq!(
            can_apply(&p(&["member", "admin"]), true).err(),
            Some(Denied::Forbidden)
        );
        assert_eq!(
            can_apply(&p(&["member", "editor"]), false).err(),
            Some(Denied::Forbidden)
        );
    }

    #[test]
    fn approve_takes_approver_or_admin_and_a_person() {
        assert!(can_approve(&p(&["member", "approver"])).is_ok());
        assert!(can_approve(&p(&["member", "admin"])).is_ok());
        assert_eq!(
            can_approve(&p(&["member", "editor"])),
            Err(Denied::Forbidden)
        );
        assert_eq!(can_approve(&Principal::cli()), Err(Denied::Forbidden));
        assert!(can_discard(&p(&["member", "editor"])).is_ok());
        assert!(can_discard(&p(&["member"])).is_err());
    }

    #[test]
    fn only_the_author_runs_a_draft() {
        let me = p(&["member", "editor"]);
        assert!(can_run_draft(&me, me.user_id()).is_ok());
        assert!(can_run_draft(&me, Some(Uuid::new_v4())).is_err());
        assert!(
            can_run_draft(&me, None).is_err(),
            "a CLI draft runs for nobody"
        );
    }

    #[test]
    fn draft_calls_are_the_authors_own() {
        let listed = [
            (slug("narrow"), Access::Read),
            (slug("wide"), Access::Write),
        ];
        assert_eq!(draft_call(&p(&["member", "editor"]), &listed), None);
        assert_eq!(
            draft_call(&p(&["member", "endpoint.narrow.call"]), &listed),
            Some(Access::Read)
        );
        assert_eq!(
            draft_call(
                &p(&["member", "endpoint.narrow.call", "endpoint.wide.call"]),
                &listed
            ),
            Some(Access::Write)
        );
        assert_eq!(
            draft_call(&p(&["member", "approver"]), &[]),
            Some(Access::Write)
        );
    }

    #[test]
    fn unapproved_application_instances_need_approver_or_admin() {
        assert!(!may_run_unapproved_application(&p(&["member", "editor"])));
        assert!(may_run_unapproved_application(&p(&["member", "approver"])));
        assert!(may_run_unapproved_application(&p(&["member", "admin"])));
    }
}
