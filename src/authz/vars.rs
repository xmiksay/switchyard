//! Scope variables (roadmap Fáze 12): who sets, replaces and deletes one, and who sees its name.
//! A space variable is `admin`'s (not versioned, like a credential); every `member` reads the
//! space's names (a definition form offers them). A personal variable is its owner's; `admin`
//! reads its name. Nobody ever reads a value. Anyone else is answered as if it did not exist.

use super::{Denied, Principal, Role};
use crate::model::Scope;

/// Setting, replacing and deleting a variable of `scope`.
pub fn can_write_vars(caller: &Principal, scope: &Scope) -> Result<(), Denied> {
    let ok = match scope {
        Scope::Space => caller.is_admin(),
        Scope::User(_) => caller.owns(scope),
    };
    if ok { Ok(()) } else { Err(Denied::NotFound) }
}

/// Reading the names of `scope`'s variables.
pub fn can_read_vars(caller: &Principal, scope: &Scope) -> Result<(), Denied> {
    let ok = match scope {
        Scope::Space => caller.perms.has(Role::Member),
        Scope::User(_) => caller.owns(scope) || caller.is_admin(),
    };
    if ok { Ok(()) } else { Err(Denied::NotFound) }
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
    fn claim_by_scope_matrix() {
        let (me, other) = (Uuid::new_v4(), Uuid::new_v4());
        let member = who(me, &["member"]);
        let editor = who(me, &["member", "editor", "approver"]);
        let admin = who(other, &["member", "admin"]);
        let mine = Scope::User(me);
        assert!(can_write_vars(&admin, &Scope::Space).is_ok());
        assert!(can_write_vars(&editor, &Scope::Space).is_err());
        assert!(can_read_vars(&member, &Scope::Space).is_ok());
        assert!(can_write_vars(&member, &mine).is_ok());
        assert!(can_write_vars(&admin, &mine).is_err());
        assert!(can_read_vars(&admin, &mine).is_ok());
        assert!(can_read_vars(&who(Uuid::new_v4(), &["member"]), &mine).is_err());
    }
}
