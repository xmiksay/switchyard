//! The Errors section (#67): whose broken state and failures a caller is shown. Like the expiry
//! report (`authz::lists_expiry`, #66) it is a to-do list, so it is narrower than reading: an
//! `admin` sees the space's items and their own personal ones, a user only their own — never
//! another user's, not even an admin. Runs are the one exception to "the space is `admin`'s":
//! a failed space run is listed to whoever may read it today (`can_read_run`, applied by the
//! run log's own visibility filter on top of [`lists_error_runs`]), so a member sees the space
//! runs they started or review. A space trigger's failures (its firings or deliveries) follow
//! the same reading rule as its runs (#88): `admin` sees every one, the holder of
//! `hook.<slug>.review` / `schedule.<slug>.review` that trigger's ([`error_triggers`]). A token
//! restricted to some endpoints sees nothing (it never reaches `/api` anyway).

use std::collections::BTreeSet;

use super::{EndpointGrants, Principal};
use crate::model::{Scope, Slug, TriggerKind};

/// Which space triggers of one kind the Errors section lists `caller` the failures of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErrorTriggers<'a> {
    All,
    /// Only these (none when empty).
    Only(BTreeSet<&'a Slug>),
}

/// Whether the Errors section lists `caller` a broken object or a trigger failure of `scope`.
pub fn lists_errors(caller: &Principal, scope: &Scope) -> bool {
    super::lists_expiry(caller, scope)
}

/// Whether the Errors section lists `caller` failed runs of `scope` at all; which of them is
/// still the run log's visibility (`server::api::access::run_visibility`).
pub fn lists_error_runs(caller: &Principal, scope: &Scope) -> bool {
    if !matches!(caller.endpoint_grants, EndpointGrants::All) || caller.user_id().is_none() {
        return false;
    }
    match scope {
        Scope::Space => true,
        Scope::User(_) => caller.owns(scope),
    }
}

/// Whose `kind` failures `caller` is listed: every trigger's when it lists the space's errors
/// (`admin`), else the ones it may review — exactly [`super::can_read_trigger`]'s claim.
pub fn error_triggers(caller: &Principal, kind: TriggerKind) -> ErrorTriggers<'_> {
    if lists_errors(caller, &Scope::Space) {
        return ErrorTriggers::All;
    }
    if !matches!(caller.endpoint_grants, EndpointGrants::All) || caller.user_id().is_none() {
        return ErrorTriggers::Only(BTreeSet::new());
    }
    ErrorTriggers::Only(
        caller
            .perms
            .reviewable_triggers()
            .into_iter()
            .filter(|(k, _)| *k == kind)
            .map(|(_, slug)| slug)
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use uuid::Uuid;

    use super::*;
    use crate::authz::Perms;

    fn who(id: Uuid, claims: &[&str]) -> Principal {
        let claims: Vec<String> = claims.iter().map(|c| (*c).to_owned()).collect();
        Principal::user(id, Arc::new(Perms::parse(&claims)), EndpointGrants::All)
    }

    #[test]
    fn claim_by_scope_matrix() {
        let (me, other) = (Uuid::new_v4(), Uuid::new_v4());
        let (mine, theirs) = (Scope::User(me), Scope::User(other));
        for claims in [
            &["member"][..],
            &["member", "editor"],
            &["member", "approver"],
            &["member", "endpoint.a.review"],
            &["member", "editor", "approver"],
        ] {
            let p = who(me, claims);
            assert!(lists_errors(&p, &mine), "{claims:?}: own items");
            assert!(!lists_errors(&p, &Scope::Space), "{claims:?}: no space");
            assert!(!lists_errors(&p, &theirs), "{claims:?}: never another's");
            assert!(lists_error_runs(&p, &mine), "{claims:?}: own runs");
            assert!(
                lists_error_runs(&p, &Scope::Space),
                "{claims:?}: space runs it may read"
            );
            assert!(
                !lists_error_runs(&p, &theirs),
                "{claims:?}: never another's runs"
            );
        }
        let admin = who(me, &["member", "admin"]);
        assert!(lists_errors(&admin, &Scope::Space));
        assert!(lists_errors(&admin, &mine));
        assert!(!lists_errors(&admin, &theirs), "not even to an admin");
        assert!(lists_error_runs(&admin, &Scope::Space));
        assert!(lists_error_runs(&admin, &mine));
        assert!(
            !lists_error_runs(&admin, &theirs),
            "an admin reads another's runs, but they are not its errors"
        );
    }

    fn only<'a>(slugs: &[&'a Slug]) -> ErrorTriggers<'a> {
        ErrorTriggers::Only(slugs.iter().copied().collect())
    }

    #[test]
    fn trigger_failures_by_claim() {
        let me = Uuid::new_v4();
        let (gh, nightly): (Slug, Slug) = ("gh".parse().unwrap(), "nightly".parse().unwrap());
        let (hook, schedule) = (TriggerKind::Hook, TriggerKind::Schedule);
        for (claims, hooks, schedules) in [
            (&["member"][..], only(&[]), only(&[])),
            (&["member", "editor", "approver"], only(&[]), only(&[])),
            (&["member", "endpoint.gh.review"], only(&[]), only(&[])),
            (&["member", "hook.gh.review"], only(&[&gh]), only(&[])),
            (&["member", "schedule.gh.review"], only(&[]), only(&[&gh])),
            (
                &["member", "hook.gh.review", "schedule.nightly.review"],
                only(&[&gh]),
                only(&[&nightly]),
            ),
            (&["member", "admin"], ErrorTriggers::All, ErrorTriggers::All),
        ] {
            let p = who(me, claims);
            assert_eq!(error_triggers(&p, hook), hooks, "{claims:?}: hooks");
            assert_eq!(
                error_triggers(&p, schedule),
                schedules,
                "{claims:?}: schedules"
            );
            // The same claim reads the trigger's own deliveries/firings and runs.
            for (kind, slug) in [(hook, &gh), (schedule, &gh), (schedule, &nightly)] {
                let listed = match error_triggers(&p, kind) {
                    ErrorTriggers::All => true,
                    ErrorTriggers::Only(s) => s.contains(slug),
                };
                assert_eq!(
                    listed,
                    crate::authz::can_read_trigger(&p, kind, slug),
                    "{claims:?} {kind:?} {slug:?}"
                );
            }
        }
    }

    #[test]
    fn tokens_without_a_person_or_restricted_see_nothing() {
        let me = Uuid::new_v4();
        let restricted = Principal::user(
            me,
            Arc::new(Perms::parse(&["member".to_owned(), "admin".to_owned()])),
            EndpointGrants::Only(BTreeSet::new()),
        );
        let space_token = Principal::space_token(Uuid::new_v4(), BTreeSet::new());
        for p in [&restricted, &space_token, &Principal::cli()] {
            for scope in [Scope::Space, Scope::User(me)] {
                assert!(!lists_error_runs(p, &scope), "{p:?} {scope:?}");
            }
        }
        for p in [&restricted, &space_token] {
            for scope in [Scope::Space, Scope::User(me)] {
                assert!(!lists_errors(p, &scope), "{p:?} {scope:?}");
            }
        }
        let reviewer = Principal::user(
            me,
            Arc::new(Perms::parse(&[
                "member".to_owned(),
                "hook.gh.review".to_owned(),
            ])),
            EndpointGrants::Only(BTreeSet::new()),
        );
        for p in [&restricted, &space_token, &reviewer] {
            assert_eq!(
                error_triggers(p, TriggerKind::Hook),
                ErrorTriggers::Only(BTreeSet::new()),
                "{p:?}"
            );
        }
    }
}
