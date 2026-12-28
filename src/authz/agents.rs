//! Who may start an agent, read its runs and write into its sessions (roadmap Fáze 7, 8). A space agent: `admin`,
//! `approver` or `agent.<slug>.call` start it (a script's manifest too, definer rights — not
//! here); its runs, and everything under them, are read by `admin`, `agent.<slug>.read` and nobody
//! else for having started it. A personal agent is its owner's. Tokens and triggers without a
//! person hold no claim: never.

use super::{EndpointGrants, Principal, Role, Subject};
use crate::model::{Scope, Slug};

pub fn can_start_agent(caller: &Principal, scope: &Scope, slug: &Slug) -> bool {
    match caller.subject {
        Subject::Cli => true,
        Subject::SpaceToken(_) | Subject::SpaceTrigger(_) | Subject::RunToken(_) => false,
        // A token restricted to some endpoints is its owner's rights ∩ those endpoints: an agent
        // is none of them, so it starts nothing.
        Subject::User(_) if !matches!(caller.endpoint_grants, EndpointGrants::All) => false,
        Subject::User(me) => match scope {
            Scope::Space => {
                let p = &caller.perms;
                p.has(Role::Admin) || p.has(Role::Approver) || p.agent_call(slug)
            }
            Scope::User(owner) => *owner == me,
        },
    }
}

/// `scope` is the agent's (`runs.agent_owner_id`), not the run's: a personal agent's child run on
/// a space endpoint is still its owner's, and never a claim holder's.
pub fn can_read_agent_run(caller: &Principal, scope: &Scope, slug: &Slug) -> bool {
    match caller.subject {
        Subject::Cli => true,
        Subject::SpaceToken(_) | Subject::SpaceTrigger(_) | Subject::RunToken(_) => false,
        Subject::User(me) => {
            caller.perms.has(Role::Admin)
                || matches!(scope, Scope::User(owner) if *owner == me)
                || (scope.is_space() && caller.perms.agent_read(slug))
        }
    }
}

/// Sending a message into a session, continuing it, stopping it (Fáze 8): a space agent's
/// sessions take `admin` or `agent.<slug>.write` — the one who started it too, nobody else for
/// having started it; a personal agent's are its owner's (an `admin` reads them, never writes).
/// Tokens restricted to some endpoints, space tokens, triggers and run tokens: never. Writing
/// implies reading the session ([`can_read_agent_session`]), not the agent's other runs.
pub fn can_write_agent_session(caller: &Principal, scope: &Scope, slug: &Slug) -> bool {
    match caller.subject {
        Subject::Cli => true,
        Subject::SpaceToken(_) | Subject::SpaceTrigger(_) | Subject::RunToken(_) => false,
        Subject::User(_) if !matches!(caller.endpoint_grants, EndpointGrants::All) => false,
        Subject::User(me) => match scope {
            Scope::Space => caller.perms.has(Role::Admin) || caller.perms.agent_write(slug),
            Scope::User(owner) => *owner == me,
        },
    }
}

/// Reading a session — its state, messages and its own runs' transcript (Fáze 8, Rozhodnutí 8):
/// whoever reads the agent's runs or may write into the session; a chat one can write into but
/// not see would be blind. A token restricted to some endpoints reads none: a session belongs to
/// no endpoint (like starting or writing into one).
pub fn can_read_agent_session(caller: &Principal, scope: &Scope, slug: &Slug) -> bool {
    if matches!(caller.subject, Subject::User(_))
        && !matches!(caller.endpoint_grants, EndpointGrants::All)
    {
        return false;
    }
    can_read_agent_run(caller, scope, slug) || can_write_agent_session(caller, scope, slug)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use uuid::Uuid;

    use super::*;
    use crate::authz::Perms;

    fn user(id: Uuid, claims: &[&str]) -> Principal {
        Principal {
            subject: Subject::User(id),
            perms: Arc::new(Perms::parse(
                &claims.iter().map(|c| c.to_string()).collect::<Vec<_>>(),
            )),
            endpoint_grants: EndpointGrants::All,
        }
    }

    #[test]
    fn the_claim_matrix() {
        let slug: Slug = "rev".parse().unwrap();
        let (me, other) = (Uuid::new_v4(), Uuid::new_v4());
        let caller = user(me, &["member", "agent.rev.call"]);
        assert!(can_start_agent(&caller, &Scope::Space, &slug));
        assert!(
            !can_read_agent_run(&caller, &Scope::Space, &slug),
            "starting is not reading"
        );
        let reader = user(me, &["member", "agent.rev.read"]);
        assert!(can_read_agent_run(&reader, &Scope::Space, &slug));
        assert!(!can_start_agent(&reader, &Scope::Space, &slug));
        assert!(can_start_agent(
            &user(me, &["member", "approver"]),
            &Scope::Space,
            &slug
        ));
        assert!(can_start_agent(&caller, &Scope::User(me), &slug));
        assert!(!can_start_agent(&caller, &Scope::User(other), &slug));
        assert!(!can_start_agent(
            &user(me, &["member", "agent.other.call"]),
            &Scope::Space,
            &slug
        ));
        let token = Principal::space_token(Uuid::new_v4(), Default::default());
        assert!(!can_start_agent(&token, &Scope::Space, &slug));
        for claims in [&["member", "admin"][..], &["member", "agent.rev.call"]] {
            let mut restricted = user(me, claims);
            restricted.endpoint_grants =
                EndpointGrants::Only(std::iter::once("x".parse().unwrap()).collect());
            assert!(
                !can_start_agent(&restricted, &Scope::Space, &slug),
                "a restricted token starts no agent: {claims:?}"
            );
            assert!(!can_start_agent(&restricted, &Scope::User(me), &slug));
            assert!(
                !can_read_agent_session(&restricted, &Scope::Space, &slug),
                "nor reads a session: {claims:?}"
            );
        }
        let reader = user(me, &["member", "agent.rev.read"]);
        assert!(
            !can_read_agent_run(&reader, &Scope::User(other), &slug),
            "a claim never reaches a personal agent"
        );
        assert!(can_read_agent_run(
            &user(me, &["member"]),
            &Scope::User(me),
            &slug
        ));
    }

    /// `can_read_run` over an agent's tree is `can_read_agent_run`, never the initiator — the
    /// same rows `store::run::visibility_cond` returns (pinned against it in `store::run_tests`).
    #[test]
    fn an_agent_tree_is_read_by_the_agent_rule_not_by_its_initiator() {
        use crate::authz::{RunRef, can_read_run};
        let slug: Slug = "rev".parse().unwrap();
        let (owner, someone) = (Uuid::new_v4(), Uuid::new_v4());
        let personal = Scope::User(owner);
        let run = |agent_scope, run_scope| RunRef {
            scope: run_scope,
            initiator: Some(someone),
            initiator_token: None,
            endpoint_slug: None,
            ancestor_endpoints: &[],
            trigger: None,
            agent: Some((agent_scope, &slug)),
            session: false,
            test: false,
        };
        let initiator = user(someone, &["member"]);
        let reader = user(someone, &["member", "agent.rev.read"]);
        let space_tree = run(&Scope::Space, &Scope::Space);
        assert!(
            !can_read_run(&initiator, space_tree),
            "starting is not reading"
        );
        assert!(can_read_run(&reader, space_tree));
        // A personal agent's child run on a space endpoint: its owner's, never a claim's.
        let personal_child = run(&personal, &Scope::Space);
        assert!(can_read_run(&user(owner, &["member"]), personal_child));
        assert!(!can_read_run(&reader, personal_child));
        assert!(can_read_run(
            &user(Uuid::new_v4(), &["member", "admin"]),
            personal_child
        ));
    }

    /// Fáze 12: a oneshot agent test may answer `pending`, so its tester reads the test run — a
    /// session's test run and other channels stay the agent rule's.
    #[test]
    fn a_oneshot_agent_test_run_is_its_testers() {
        use crate::authz::{RunRef, can_read_run};
        let slug: Slug = "rev".parse().unwrap();
        let (tester, other) = (Uuid::new_v4(), Uuid::new_v4());
        let run = |test, session| RunRef {
            scope: &Scope::Space,
            initiator: Some(tester),
            initiator_token: None,
            endpoint_slug: None,
            ancestor_endpoints: &[],
            trigger: None,
            agent: Some((&Scope::Space, &slug)),
            session,
            test,
        };
        let approver = user(tester, &["member", "approver"]);
        assert!(can_read_run(&approver, run(true, false)));
        assert!(!can_read_run(&approver, run(false, false)));
        assert!(!can_read_run(&approver, run(true, true)));
        assert!(!can_read_run(
            &user(other, &["member", "approver"]),
            run(true, false)
        ));
    }

    #[test]
    fn a_session_is_read_by_its_readers_and_its_writers() {
        let slug: Slug = "chat".parse().unwrap();
        let (me, other) = (Uuid::new_v4(), Uuid::new_v4());
        let space = Scope::Space;
        let cases: [(&[&str], bool); 7] = [
            (&["member", "agent.chat.read"], true),
            (&["member", "agent.chat.write"], true),
            (&["member", "admin"], true),
            (&["member", "agent.chat.call"], false),
            (&["member", "approver"], false),
            (&["member", "agent.other.write"], false),
            (&["member"], false),
        ];
        for (claims, want) in cases {
            assert_eq!(
                can_read_agent_session(&user(me, claims), &space, &slug),
                want,
                "{claims:?}"
            );
        }
        let writer = user(me, &["member", "agent.chat.write"]);
        assert!(!can_read_agent_session(&writer, &Scope::User(other), &slug));
        assert!(can_read_agent_session(
            &user(me, &["member"]),
            &Scope::User(me),
            &slug
        ));
        assert!(
            can_read_agent_session(&user(me, &["member", "admin"]), &Scope::User(other), &slug),
            "an admin reads a personal session"
        );
        let mut restricted = writer.clone();
        restricted.endpoint_grants =
            EndpointGrants::Only(std::iter::once("x".parse().unwrap()).collect());
        assert!(!can_read_agent_session(&restricted, &space, &slug));

        // The session's own runs, not the rest of the agent's tree.
        use crate::authz::{RunRef, can_read_run};
        let run = |session| RunRef {
            scope: &space,
            initiator: Some(other),
            initiator_token: None,
            endpoint_slug: None,
            ancestor_endpoints: &[],
            trigger: None,
            agent: Some((&space, &slug)),
            session,
            test: false,
        };
        assert!(can_read_run(&writer, run(true)));
        assert!(!can_read_run(&writer, run(false)));
        assert!(!can_read_run(&restricted, run(true)));
        assert!(!can_read_run(
            &user(me, &["member", "agent.other.write"]),
            run(true)
        ));
    }

    #[test]
    fn writing_into_a_session_is_its_own_claim() {
        let slug: Slug = "chat".parse().unwrap();
        let (me, other) = (Uuid::new_v4(), Uuid::new_v4());
        let space = Scope::Space;
        let cases: [(&[&str], bool); 6] = [
            (&["member", "agent.chat.write"], true),
            (&["member", "admin"], true),
            (&["member", "agent.chat.call", "agent.chat.read"], false),
            (&["member", "approver"], false),
            (&["member", "agent.other.write"], false),
            (&["member"], false),
        ];
        for (claims, want) in cases {
            assert_eq!(
                can_write_agent_session(&user(me, claims), &space, &slug),
                want,
                "{claims:?}"
            );
        }
        let writer = user(me, &["member", "agent.chat.write"]);
        assert!(
            !can_read_agent_run(&writer, &space, &slug),
            "writing does not read the agent's other runs"
        );
        assert!(can_write_agent_session(
            &user(me, &["member"]),
            &Scope::User(me),
            &slug
        ));
        assert!(
            !can_write_agent_session(&user(me, &["member", "admin"]), &Scope::User(other), &slug),
            "an admin reads a personal session, never writes"
        );
        assert!(!can_write_agent_session(
            &writer,
            &Scope::User(other),
            &slug
        ));
        let mut restricted = user(me, &["member", "admin"]);
        restricted.endpoint_grants =
            EndpointGrants::Only(std::iter::once("x".parse().unwrap()).collect());
        assert!(!can_write_agent_session(&restricted, &space, &slug));
        let token = Principal::space_token(Uuid::new_v4(), Default::default());
        assert!(!can_write_agent_session(&token, &space, &slug));
    }
}
