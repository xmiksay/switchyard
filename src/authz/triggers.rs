//! Triggers (roadmap Fáze 3, Rozhodnutí 3): who manages a hook or schedule and who reads its
//! deliveries / firings and runs. Triggers belong to the space alone (Fáze H).
//!
//! - **Managing:** `admin`'s alone (approvals: not versioned, changed at once). A member is
//!   refused (`403`), anyone else is told it does not exist.
//! - **Reading** its deliveries, firings and runs: `admin` and the holder of
//!   `hook.<slug>.review` / `schedule.<slug>.review` (exact match, like
//!   `endpoint.<slug>.review`). A trigger's *definition* is read like any space object.
//! - **Targets:** an approved space script (`store::hook::target_id`), checked on save and
//!   enable and again on every fire.

use crate::model::{Slug, TriggerKind};

use super::{Denied, Principal, Role};

pub fn can_manage_trigger(caller: &Principal) -> Result<(), Denied> {
    if caller.is_cli() || caller.perms.has(Role::Admin) {
        Ok(())
    } else if caller.perms.has(Role::Member) {
        Err(Denied::Forbidden)
    } else {
        Err(Denied::NotFound)
    }
}

/// Reads a trigger's deliveries or firings (and its runs, `can_read_run`).
pub fn can_read_trigger(caller: &Principal, kind: TriggerKind, slug: &Slug) -> bool {
    caller.is_admin() || caller.perms.trigger_review(kind, slug)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use uuid::Uuid;

    use super::*;
    use crate::authz::{EndpointGrants, Perms};
    use crate::model::Scope;

    fn user(id: Uuid, claims: &[&str]) -> Principal {
        let claims: Vec<String> = claims.iter().map(|c| (*c).to_owned()).collect();
        Principal::user(id, Arc::new(Perms::parse(&claims)), EndpointGrants::All)
    }

    fn slug(s: &str) -> Slug {
        s.parse().unwrap()
    }

    #[test]
    fn only_admin_manages_triggers() {
        let editor = user(Uuid::new_v4(), &["member", "editor", "approver"]);
        let admin = user(Uuid::new_v4(), &["member", "admin"]);
        let stranger = user(Uuid::new_v4(), &[]);
        assert_eq!(can_manage_trigger(&editor), Err(Denied::Forbidden));
        assert_eq!(can_manage_trigger(&admin), Ok(()));
        assert_eq!(can_manage_trigger(&stranger), Err(Denied::NotFound));
    }

    #[test]
    fn trigger_review_is_exact_and_per_kind() {
        let reviewer = user(Uuid::new_v4(), &["member", "hook.gh.review"]);
        let approver = user(
            Uuid::new_v4(),
            &["member", "approver", "endpoint.gh.review"],
        );
        assert!(can_read_trigger(&reviewer, TriggerKind::Hook, &slug("gh")));
        assert!(!can_read_trigger(
            &reviewer,
            TriggerKind::Schedule,
            &slug("gh")
        ));
        assert!(!can_read_trigger(
            &reviewer,
            TriggerKind::Hook,
            &slug("gh2")
        ));
        assert!(!can_read_trigger(&approver, TriggerKind::Hook, &slug("gh")));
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
            session: false,
            test: false,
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
