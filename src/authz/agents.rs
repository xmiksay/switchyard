//! Who may start an agent and read its runs (roadmap Fáze 7, Rozhodnutí 7). A space agent: `admin`,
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
}
