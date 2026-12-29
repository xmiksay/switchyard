//! Tags (issue #53): who manages the tag store and who tags an object. Tags are orientation only
//! — not versioned, outside every definition — so a retag applies at once, without approval,
//! even on a space object.
//!
//! - **The store** (create, change, delete a tag): `admin` alone. A member is refused (`403`,
//!   the store is no secret to them — every member reads it); anyone else is told it does not
//!   exist.
//! - **Tagging an object:** whoever may change the object — exactly that kind's write rule
//!   ([`TagRule`]). A personal object is its owner's alone (`admin` included in "everyone
//!   else", told it does not exist), so tagging never reveals another user's object.

use super::{Denied, Principal, Role};
use crate::model::{Scope, TagKind};

/// Which write rule a kind's objects follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagRule {
    /// Space: `editor` or `admin`; personal: the owner ([`super::can_write`]).
    Definition,
    /// Space: `admin` only; personal: the owner ([`super::can_write_credentials`]) — external
    /// apps, authorizations, hooks, schedules, tokens, plugins (space-only) and scope variables
    /// (the vars API's own write rule: space `admin`, personal its owner).
    AdminOnly,
    /// [`super::can_manage_runner`]: a personal runner only while personal runners are on.
    Runner { personal_on: bool },
}

impl TagRule {
    pub fn of(kind: TagKind, personal_runners: bool) -> Self {
        match kind {
            TagKind::Service
            | TagKind::ApiCall
            | TagKind::Instance
            | TagKind::Script
            | TagKind::Command
            | TagKind::Agent
            | TagKind::Skill
            | TagKind::Endpoint => TagRule::Definition,
            TagKind::Authorization
            | TagKind::ExternalApp
            | TagKind::Hook
            | TagKind::Schedule
            | TagKind::Token
            | TagKind::Plugin
            | TagKind::Var => TagRule::AdminOnly,
            TagKind::Runner => TagRule::Runner {
                personal_on: personal_runners,
            },
        }
    }
}

/// Creating, changing and deleting a tag of the store.
pub fn can_manage_tags(caller: &Principal) -> Result<(), Denied> {
    if caller.is_admin() {
        Ok(())
    } else if caller.perms.has(Role::Member) {
        Err(Denied::Forbidden)
    } else {
        Err(Denied::NotFound)
    }
}

/// Setting the tags of an object of `scope` the caller can already read (the API checked that,
/// answering `404` otherwise).
pub fn can_tag(caller: &Principal, rule: TagRule, scope: &Scope) -> Result<(), Denied> {
    match rule {
        TagRule::Definition => super::can_write(caller, scope),
        TagRule::AdminOnly => super::can_write_credentials(caller, scope),
        // A space runner every member sees: refused as such, not hidden (`403`).
        TagRule::Runner { personal_on } => super::can_manage_runner(caller, scope, personal_on)
            .map_err(|denied| match scope {
                Scope::Space if super::can_read_runner(caller, scope).is_ok() => Denied::Forbidden,
                _ => denied,
            }),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use uuid::Uuid;

    use super::*;
    use crate::authz::{EndpointGrants, Perms};

    fn who(id: Uuid, claims: &[&str]) -> Principal {
        let claims: Vec<String> = claims.iter().map(|c| (*c).to_owned()).collect();
        Principal::user(id, Arc::new(Perms::parse(&claims)), EndpointGrants::All)
    }

    #[test]
    fn only_admin_manages_the_store() {
        let id = Uuid::new_v4();
        assert_eq!(can_manage_tags(&who(id, &["member", "admin"])), Ok(()));
        assert_eq!(can_manage_tags(&Principal::cli()), Ok(()));
        for claims in [&["member", "editor", "approver"][..], &["member"]] {
            assert_eq!(can_manage_tags(&who(id, claims)), Err(Denied::Forbidden));
        }
        assert_eq!(can_manage_tags(&who(id, &[])), Err(Denied::NotFound));
    }

    /// The claim × scope × rule matrix of tagging an object.
    #[test]
    fn tagging_follows_the_kinds_write_rule() {
        let (me, other) = (Uuid::new_v4(), Uuid::new_v4());
        let member = who(me, &["member"]);
        let editor = who(me, &["member", "editor"]);
        let admin = who(other, &["member", "admin"]);
        let mine = Scope::User(me);
        let space = Scope::Space;
        let def = TagRule::Definition;
        let adm = TagRule::AdminOnly;
        let runner = TagRule::Runner { personal_on: true };

        // An editor tags a space definition at once (no approval), not an admin-only object.
        assert_eq!(can_tag(&editor, def, &space), Ok(()));
        assert_eq!(can_tag(&editor, adm, &space), Err(Denied::Forbidden));
        assert_eq!(can_tag(&editor, runner, &space), Err(Denied::Forbidden));
        // A member reads the space but tags nothing of it.
        assert_eq!(can_tag(&member, def, &space), Err(Denied::Forbidden));
        assert_eq!(can_tag(&member, runner, &space), Err(Denied::Forbidden));
        assert_eq!(can_tag(&member, adm, &space), Err(Denied::Forbidden));
        // Admin tags every space object.
        for rule in [def, adm, runner] {
            assert_eq!(can_tag(&admin, rule, &space), Ok(()), "{rule:?}");
        }
        // A personal object: its owner, whatever the rule; anyone else — admin too — gets the
        // answer a missing object gets.
        for rule in [def, adm, runner] {
            assert_eq!(can_tag(&member, rule, &mine), Ok(()), "{rule:?}");
            assert_eq!(
                can_tag(&admin, rule, &mine),
                Err(Denied::NotFound),
                "{rule:?}"
            );
            assert_eq!(
                can_tag(&who(other, &["member", "editor"]), rule, &mine),
                Err(Denied::NotFound),
                "{rule:?}"
            );
        }
        assert_eq!(
            can_tag(&member, TagRule::Runner { personal_on: false }, &mine),
            Err(Denied::NotFound)
        );
    }

    /// A plugin (space-only) and a scope variable: the plugin and vars APIs' own write rules —
    /// space `admin` (a member is refused, the lists are no secret), a personal variable its
    /// owner's alone.
    #[test]
    fn plugins_and_vars_follow_their_apis() {
        let (me, other) = (Uuid::new_v4(), Uuid::new_v4());
        let member = who(me, &["member"]);
        let editor = who(me, &["member", "editor", "approver"]);
        let admin = who(other, &["member", "admin"]);
        for kind in [TagKind::Plugin, TagKind::Var] {
            let rule = TagRule::of(kind, true);
            assert_eq!(can_tag(&admin, rule, &Scope::Space), Ok(()), "{kind}");
            for p in [&member, &editor] {
                assert_eq!(
                    can_tag(p, rule, &Scope::Space),
                    Err(Denied::Forbidden),
                    "{kind}"
                );
            }
        }
        let var = TagRule::of(TagKind::Var, true);
        let mine = Scope::User(me);
        assert_eq!(can_tag(&member, var, &mine), Ok(()));
        assert_eq!(can_tag(&admin, var, &mine), Err(Denied::NotFound));
        assert_eq!(
            can_tag(&who(other, &["member"]), var, &mine),
            Err(Denied::NotFound)
        );
    }

    #[test]
    fn every_kind_has_its_rule() {
        assert_eq!(TagRule::of(TagKind::ApiCall, true), TagRule::Definition);
        assert_eq!(TagRule::of(TagKind::Hook, true), TagRule::AdminOnly);
        assert_eq!(TagRule::of(TagKind::ExternalApp, true), TagRule::AdminOnly);
        assert_eq!(TagRule::of(TagKind::Plugin, true), TagRule::AdminOnly);
        assert_eq!(TagRule::of(TagKind::Var, true), TagRule::AdminOnly);
        assert_eq!(
            TagRule::of(TagKind::Runner, false),
            TagRule::Runner { personal_on: false }
        );
    }
}
