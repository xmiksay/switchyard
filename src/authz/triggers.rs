//! Triggers (roadmap Fáze 3, Rozhodnutí 3): who manages a hook or schedule, who reads its
//! deliveries / firings and runs, and which scripts a trigger may start.
//!
//! - **Managing:** a space trigger is `admin`'s alone (approvals: not versioned, changed at
//!   once); a personal one its owner's. Everyone else who may read it is refused (`403`), the
//!   rest are told it does not exist.
//! - **Reading** its deliveries, firings and runs: `admin`, the holder of `hook.<slug>.review` /
//!   `schedule.<slug>.review` (exact match, like `endpoint.<slug>.review`) for a space trigger,
//!   the owner for a personal one. A trigger's *definition* is read like any space object.
//! - **Targets:** a space trigger starts an approved space script; a personal one its owner's own
//!   script, or an approved space script when the owner holds `script.<slug>.call` (or `admin`)
//!   — checked on save and enable and again on every fire.

use crate::model::{Scope, Slug, TriggerKind};

use super::{Denied, Principal, Role};

pub fn can_manage_trigger(caller: &Principal, scope: &Scope) -> Result<(), Denied> {
    match scope {
        _ if caller.is_cli() => Ok(()),
        Scope::Space if caller.perms.has(Role::Admin) => Ok(()),
        Scope::Space if caller.perms.has(Role::Member) => Err(Denied::Forbidden),
        Scope::Space => Err(Denied::NotFound),
        Scope::User(_) if caller.owns(scope) => Ok(()),
        Scope::User(_) => Err(Denied::NotFound),
    }
}

/// Reads a trigger's deliveries or firings (and its runs, `can_read_run`).
pub fn can_read_trigger(caller: &Principal, kind: TriggerKind, slug: &Slug, scope: &Scope) -> bool {
    if caller.is_admin() {
        return true;
    }
    match scope {
        Scope::Space => caller.perms.trigger_review(kind, slug),
        Scope::User(_) => caller.owns(scope),
    }
}

/// May a trigger of `trigger_scope`, acting as `who` (its owner, for a personal one), start
/// script `script` of `script_scope`?
pub fn may_start_script(
    who: &Principal,
    trigger_scope: &Scope,
    script: &Slug,
    script_scope: &Scope,
) -> bool {
    match (trigger_scope, script_scope) {
        (Scope::Space, Scope::Space) => true,
        (Scope::Space, Scope::User(_)) => false,
        (Scope::User(owner), Scope::User(script_owner)) => owner == script_owner,
        (Scope::User(_), Scope::Space) => who.is_admin() || who.perms.script_call(script),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use uuid::Uuid;

    use super::*;
    use crate::authz::{EndpointGrants, Perms};

    fn user(id: Uuid, claims: &[&str]) -> Principal {
        let claims: Vec<String> = claims.iter().map(|c| (*c).to_owned()).collect();
        Principal::user(id, Arc::new(Perms::parse(&claims)), EndpointGrants::All)
    }

    fn slug(s: &str) -> Slug {
        s.parse().unwrap()
    }

    #[test]
    fn only_admin_manages_space_triggers_and_only_the_owner_personal_ones() {
        let me = Uuid::new_v4();
        let mine = Scope::User(me);
        let theirs = Scope::User(Uuid::new_v4());
        let editor = user(me, &["member", "editor", "approver"]);
        let admin = user(Uuid::new_v4(), &["member", "admin"]);
        assert_eq!(
            can_manage_trigger(&editor, &Scope::Space),
            Err(Denied::Forbidden)
        );
        assert_eq!(can_manage_trigger(&admin, &Scope::Space), Ok(()));
        assert_eq!(can_manage_trigger(&editor, &mine), Ok(()));
        assert_eq!(can_manage_trigger(&editor, &theirs), Err(Denied::NotFound));
        assert_eq!(can_manage_trigger(&admin, &theirs), Err(Denied::NotFound));
    }

    #[test]
    fn trigger_review_is_exact_and_per_kind() {
        let reviewer = user(Uuid::new_v4(), &["member", "hook.gh.review"]);
        let approver = user(
            Uuid::new_v4(),
            &["member", "approver", "endpoint.gh.review"],
        );
        let space = Scope::Space;
        assert!(can_read_trigger(
            &reviewer,
            TriggerKind::Hook,
            &slug("gh"),
            &space
        ));
        assert!(!can_read_trigger(
            &reviewer,
            TriggerKind::Schedule,
            &slug("gh"),
            &space
        ));
        assert!(!can_read_trigger(
            &reviewer,
            TriggerKind::Hook,
            &slug("gh2"),
            &space
        ));
        assert!(!can_read_trigger(
            &approver,
            TriggerKind::Hook,
            &slug("gh"),
            &space
        ));
    }

    #[test]
    fn a_personal_trigger_reaches_a_space_script_only_with_its_call_claim() {
        let me = Uuid::new_v4();
        let mine = Scope::User(me);
        let plain = user(me, &["member"]);
        let granted = user(me, &["member", "script.sync.call"]);
        let s = slug("sync");
        assert!(!may_start_script(&plain, &mine, &s, &Scope::Space));
        assert!(may_start_script(&granted, &mine, &s, &Scope::Space));
        assert!(may_start_script(&plain, &mine, &s, &mine));
        assert!(!may_start_script(
            &plain,
            &mine,
            &s,
            &Scope::User(Uuid::new_v4())
        ));
        assert!(!may_start_script(&plain, &Scope::Space, &s, &mine));
        let trigger = Principal::space_trigger(Uuid::new_v4());
        assert!(may_start_script(&trigger, &Scope::Space, &s, &Scope::Space));
    }

    #[test]
    fn a_space_trigger_run_is_read_by_its_reviewers_not_by_approvers() {
        let gh: Slug = "gh".parse().unwrap();
        let run = crate::authz::RunRef {
            scope: &Scope::Space,
            initiator: None,
            initiator_token: None,
            endpoint_slug: None,
            ancestor_endpoints: &[],
            trigger: Some((TriggerKind::Hook, &gh)),
            agent: None,
        };
        let claims = |c: &[&str]| {
            let c: Vec<String> = c.iter().map(|s| (*s).to_owned()).collect();
            Principal::user(
                Uuid::new_v4(),
                Arc::new(Perms::parse(&c)),
                EndpointGrants::All,
            )
        };
        assert!(crate::authz::can_read_run(
            &claims(&["member", "hook.gh.review"]),
            run
        ));
        assert!(!crate::authz::can_read_run(
            &claims(&["member", "schedule.gh.review"]),
            run
        ));
        assert!(!crate::authz::can_read_run(
            &claims(&["member", "approver"]),
            run
        ));
        assert!(crate::authz::can_read_run(
            &claims(&["member", "admin"]),
            run
        ));
    }
}
