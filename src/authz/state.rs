//! Script state browsed and edited by a person (issue #81): who reads and who changes which
//! partition. The space's state: every `member` reads, `admin` writes. A personal partition: its
//! owner only — an `admin` does not read another user's values. A draft layer (the state draft
//! runs of a pending version write): its draft's author and `admin` alone, read and write — not
//! every member who reads the draft, because a draft run may store what it fetched with its
//! author's delegated credentials. A partition the caller may not read is answered as missing;
//! one it reads but may not write is `Forbidden`.

use uuid::Uuid;

use super::{Denied, Principal, Role};

/// A state partition as authorization sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateRealm {
    Space,
    Personal(Uuid),
    /// A pending version's layer; `author` is its current pending version's (`None`: the CLI).
    Draft {
        author: Option<Uuid>,
    },
}

/// Listing and reading the entries of `realm` (never a `hash` entry's value: nobody reads that).
pub fn can_read_state(caller: &Principal, realm: StateRealm) -> Result<(), Denied> {
    let ok = match realm {
        _ if caller.is_cli() => true,
        StateRealm::Space => caller.perms.has(Role::Member),
        StateRealm::Personal(owner) => caller.user_id() == Some(owner),
        // A draft run may store data fetched with its author's delegated credentials, so the
        // layer is no more readable than the author's own personal state, plus `admin`
        // (who decides the draft). A CLI-authored draft (`None`) is `admin`'s alone.
        StateRealm::Draft { author } => {
            caller.is_admin() || (caller.user_id().is_some() && caller.user_id() == author)
        }
    };
    if ok { Ok(()) } else { Err(Denied::NotFound) }
}

/// Setting, deleting and re-timing an entry of `realm`.
pub fn can_write_state(caller: &Principal, realm: StateRealm) -> Result<(), Denied> {
    can_read_state(caller, realm)?;
    let ok = match realm {
        StateRealm::Space => caller.is_admin(),
        StateRealm::Personal(_) | StateRealm::Draft { .. } => true,
    };
    if ok { Ok(()) } else { Err(Denied::Forbidden) }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::authz::{EndpointGrants, Perms};

    fn who(id: Uuid, claims: &[&str]) -> Principal {
        let claims: Vec<String> = claims.iter().map(|c| (*c).to_owned()).collect();
        Principal::user(id, Arc::new(Perms::parse(&claims)), EndpointGrants::All)
    }

    #[test]
    fn claim_by_partition_matrix() {
        let (me, author, other) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let member = who(me, &["member"]);
        let editor = who(me, &["member", "editor", "approver"]);
        let admin = who(other, &["member", "admin"]);
        let drafter = who(author, &["member", "editor"]);
        let outsider = who(Uuid::new_v4(), &[]);
        let space = StateRealm::Space;
        let mine = StateRealm::Personal(me);
        let draft = StateRealm::Draft {
            author: Some(author),
        };
        let cli_draft = StateRealm::Draft { author: None };

        // The space: members read, only admin writes.
        assert_eq!(can_read_state(&member, space), Ok(()));
        assert_eq!(can_write_state(&member, space), Err(Denied::Forbidden));
        assert_eq!(can_write_state(&editor, space), Err(Denied::Forbidden));
        assert_eq!(can_write_state(&admin, space), Ok(()));
        assert_eq!(can_read_state(&outsider, space), Err(Denied::NotFound));

        // Personal: the owner alone; an admin is told it does not exist.
        assert_eq!(can_write_state(&member, mine), Ok(()));
        assert_eq!(can_read_state(&admin, mine), Err(Denied::NotFound));
        assert_eq!(can_write_state(&admin, mine), Err(Denied::NotFound));
        assert_eq!(can_read_state(&drafter, mine), Err(Denied::NotFound));

        // A draft layer: its author and admin read and write; to anyone else it does not exist.
        for other in [&member, &editor, &outsider] {
            assert_eq!(can_read_state(other, draft), Err(Denied::NotFound));
            assert_eq!(can_write_state(other, draft), Err(Denied::NotFound));
        }
        assert_eq!(can_read_state(&drafter, draft), Ok(()));
        assert_eq!(can_write_state(&drafter, draft), Ok(()));
        assert_eq!(can_read_state(&admin, draft), Ok(()));
        assert_eq!(can_write_state(&admin, draft), Ok(()));
        // A CLI-authored draft: admin alone.
        assert_eq!(can_read_state(&drafter, cli_draft), Err(Denied::NotFound));
        assert_eq!(can_write_state(&drafter, cli_draft), Err(Denied::NotFound));
        assert_eq!(can_read_state(&admin, cli_draft), Ok(()));
        assert_eq!(can_write_state(&admin, cli_draft), Ok(()));

        // The CLI holds the database anyway.
        let cli = Principal::cli();
        assert_eq!(can_write_state(&cli, StateRealm::Personal(other)), Ok(()));
        assert_eq!(can_write_state(&cli, space), Ok(()));
        assert_eq!(can_read_state(&cli, draft), Ok(()));
    }

    #[test]
    fn identities_without_a_person_never_write_a_draft() {
        let token = Principal::space_token(Uuid::new_v4(), Default::default());
        let realm = StateRealm::Draft { author: None };
        assert_eq!(can_read_state(&token, realm), Err(Denied::NotFound));
        assert_eq!(
            can_read_state(&token, StateRealm::Space),
            Err(Denied::NotFound)
        );
    }
}
