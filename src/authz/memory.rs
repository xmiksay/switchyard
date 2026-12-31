//! Who reads and who changes an agent's memory (issue #65). A space agent's: `admin`,
//! `agent.<slug>.read` and `agent.<slug>.write` read it; `admin` and `agent.<slug>.write` edit,
//! delete and acknowledge — the rule of writing into its sessions. A personal agent's: its owner
//! alone — an `admin` does not read it: memory is content (like personal script state, #81), not
//! metadata. A draft layer's: its draft's author and `admin`. Tokens restricted to some endpoints,
//! space tokens, triggers and run tokens: never (memory belongs to no endpoint). A memory the
//! caller may not read is missing ([`Denied::NotFound`]); one it reads but may not change is
//! [`Denied::Forbidden`].

use uuid::Uuid;

use super::{Denied, EndpointGrants, Principal, Role, Subject};
use crate::model::{Scope, Slug};

pub fn can_read_agent_memory(caller: &Principal, scope: &Scope, slug: &Slug) -> Result<(), Denied> {
    let ok = match caller.subject {
        Subject::Cli => true,
        Subject::SpaceToken(_) | Subject::SpaceTrigger(_) | Subject::RunToken(_) => false,
        Subject::User(_) if !matches!(caller.endpoint_grants, EndpointGrants::All) => false,
        Subject::User(me) => match scope {
            Scope::Space => {
                let p = &caller.perms;
                p.has(Role::Admin) || p.agent_read(slug) || p.agent_write(slug)
            }
            Scope::User(owner) => *owner == me,
        },
    };
    if ok { Ok(()) } else { Err(Denied::NotFound) }
}

/// Editing or deleting a memory file and acknowledging changes.
pub fn can_write_agent_memory(
    caller: &Principal,
    scope: &Scope,
    slug: &Slug,
) -> Result<(), Denied> {
    can_read_agent_memory(caller, scope, slug)?;
    if super::can_write_agent_session(caller, scope, slug) {
        Ok(())
    } else {
        Err(Denied::Forbidden)
    }
}

/// Reading a draft layer of an agent's memory (`author`: its pending version's; `None`: the
/// CLI's): a draft run may store what it fetched with its author's delegated credentials. The
/// layer's own rule — it takes no claim on the agent (its author may hold none); a token
/// restricted to some endpoints never.
pub fn can_read_memory_layer(caller: &Principal, author: Option<Uuid>) -> Result<(), Denied> {
    let unrestricted = matches!(caller.endpoint_grants, EndpointGrants::All);
    let ok = caller.is_cli()
        || (unrestricted && caller.is_admin())
        || (unrestricted && caller.user_id().is_some() && caller.user_id() == author);
    if ok { Ok(()) } else { Err(Denied::NotFound) }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::authz::Perms;

    fn who(id: Uuid, claims: &[&str]) -> Principal {
        let claims: Vec<String> = claims.iter().map(|c| (*c).to_owned()).collect();
        Principal::user(id, Arc::new(Perms::parse(&claims)), EndpointGrants::All)
    }

    #[test]
    fn claim_by_scope_matrix() {
        let slug: Slug = "rev".parse().unwrap();
        let (me, other) = (Uuid::new_v4(), Uuid::new_v4());
        let space = Scope::Space;
        let reader = who(me, &["member", "agent.rev.read"]);
        let writer = who(me, &["member", "agent.rev.write"]);
        let admin = who(other, &["member", "admin"]);
        let member = who(me, &["member", "agent.rev.call", "editor", "approver"]);

        assert_eq!(can_read_agent_memory(&reader, &space, &slug), Ok(()));
        assert_eq!(
            can_write_agent_memory(&reader, &space, &slug),
            Err(Denied::Forbidden)
        );
        assert_eq!(can_write_agent_memory(&writer, &space, &slug), Ok(()));
        assert_eq!(can_write_agent_memory(&admin, &space, &slug), Ok(()));
        assert_eq!(
            can_read_agent_memory(&member, &space, &slug),
            Err(Denied::NotFound),
            "calling, editing or approving is not reading memory"
        );
        let other_agent: Slug = "other".parse().unwrap();
        assert_eq!(
            can_read_agent_memory(&writer, &space, &other_agent),
            Err(Denied::NotFound)
        );

        // Personal: the owner alone; an admin is told it does not exist.
        let mine = Scope::User(me);
        assert_eq!(can_write_agent_memory(&reader, &mine, &slug), Ok(()));
        assert_eq!(
            can_read_agent_memory(&admin, &mine, &slug),
            Err(Denied::NotFound)
        );
        assert_eq!(
            can_read_agent_memory(&reader, &Scope::User(other), &slug),
            Err(Denied::NotFound)
        );

        // No person, or a token restricted to some endpoints: never.
        let token = Principal::space_token(Uuid::new_v4(), Default::default());
        assert_eq!(
            can_read_agent_memory(&token, &space, &slug),
            Err(Denied::NotFound)
        );
        let mut restricted = who(me, &["member", "admin"]);
        restricted.endpoint_grants =
            EndpointGrants::Only(std::iter::once("x".parse().unwrap()).collect());
        assert_eq!(
            can_read_agent_memory(&restricted, &space, &slug),
            Err(Denied::NotFound)
        );
        assert_eq!(
            can_read_agent_memory(&restricted, &mine, &slug),
            Err(Denied::NotFound)
        );
        let cli = Principal::cli();
        assert_eq!(can_write_agent_memory(&cli, &mine, &slug), Ok(()));
    }

    #[test]
    fn a_layer_is_its_authors_and_admins() {
        let (author, me) = (Uuid::new_v4(), Uuid::new_v4());
        let drafter = who(author, &["member", "editor"]);
        let reader = who(me, &["member", "agent.rev.read", "agent.rev.write"]);
        let admin = who(me, &["member", "admin"]);
        assert_eq!(can_read_memory_layer(&drafter, Some(author)), Ok(()));
        assert_eq!(can_read_memory_layer(&admin, Some(author)), Ok(()));
        assert_eq!(can_read_memory_layer(&admin, None), Ok(()));
        assert_eq!(
            can_read_memory_layer(&reader, Some(author)),
            Err(Denied::NotFound)
        );
        assert_eq!(can_read_memory_layer(&drafter, None), Err(Denied::NotFound));
        let mut restricted = who(author, &["member", "admin"]);
        restricted.endpoint_grants =
            EndpointGrants::Only(std::iter::once("x".parse().unwrap()).collect());
        assert_eq!(
            can_read_memory_layer(&restricted, Some(author)),
            Err(Denied::NotFound)
        );
    }
}
