//! Runners (roadmap Fáze 6): who registers, changes and revokes one, and who sees it. A space
//! runner is `admin`'s (the CLI too); every `member` reads the space's (the command form offers
//! their labels) but only `admin` sees a token prefix. A personal runner is its owner's — while
//! personal runners are on (`SY_PERSONAL_RUNNERS`, Rozhodnutí 6/O5) — and `admin` reads it.
//! Anyone else is answered as if it did not exist (`404`).

use super::{Denied, Principal, Role};
use crate::model::Scope;

/// Registering, changing, revoking and deleting a runner of `scope`.
pub fn can_manage_runner(
    caller: &Principal,
    scope: &Scope,
    personal_on: bool,
) -> Result<(), Denied> {
    let ok = match scope {
        Scope::Space => caller.is_admin(),
        Scope::User(_) => personal_on && caller.owns(scope),
    };
    if ok { Ok(()) } else { Err(Denied::NotFound) }
}

/// Reading a runner of `scope`.
pub fn can_read_runner(caller: &Principal, scope: &Scope) -> Result<(), Denied> {
    let ok = match scope {
        Scope::Space => caller.is_cli() || caller.perms.has(Role::Member),
        Scope::User(_) => caller.owns(scope) || caller.is_admin(),
    };
    if ok { Ok(()) } else { Err(Denied::NotFound) }
}

/// Whether the caller sees the runner's token prefix: its manager or an `admin`.
pub fn sees_token_prefix(caller: &Principal, scope: &Scope) -> bool {
    caller.is_admin() || caller.owns(scope)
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
        let admin = who(other, &["member", "admin"]);
        let editor = who(me, &["member", "editor", "approver"]);
        let mine = Scope::User(me);
        assert!(can_manage_runner(&admin, &Scope::Space, true).is_ok());
        assert!(can_manage_runner(&editor, &Scope::Space, true).is_err());
        assert!(can_manage_runner(&member, &mine, true).is_ok());
        assert!(
            can_manage_runner(&member, &mine, false).is_err(),
            "personal runners off"
        );
        assert!(
            can_manage_runner(&admin, &mine, true).is_err(),
            "admin only reads"
        );
        assert!(can_read_runner(&member, &Scope::Space).is_ok());
        assert!(can_read_runner(&admin, &mine).is_ok());
        assert!(can_read_runner(&who(other, &["member"]), &mine).is_err());
        assert!(!sees_token_prefix(&member, &Scope::Space));
        assert!(sees_token_prefix(&admin, &Scope::Space));
        assert!(sees_token_prefix(&member, &mine));
        assert!(can_manage_runner(&Principal::cli(), &Scope::Space, true).is_ok());
    }
}
