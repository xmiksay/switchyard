//! The expiry report (#66): whose expiring tokens and credentials a caller is shown. Narrower
//! than reading: an `admin` sees the space's items (space tokens, authorizations, runners) and
//! their own personal ones, never another user's — the report is a to-do list of what the
//! caller can renew, and a foreign user's items are not theirs to renew. A token restricted to
//! some endpoints sees nothing (it never reaches `/api` anyway).

use super::{EndpointGrants, Principal};
use crate::model::Scope;

/// Whether the expiry report lists `caller` an item of `scope`.
pub fn lists_expiry(caller: &Principal, scope: &Scope) -> bool {
    if !matches!(caller.endpoint_grants, EndpointGrants::All) {
        return false;
    }
    match scope {
        Scope::Space => caller.is_admin(),
        Scope::User(_) => caller.owns(scope),
    }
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
        let mine = Scope::User(me);
        let theirs = Scope::User(other);
        for claims in [
            &["member"][..],
            &["member", "editor"],
            &["member", "approver"],
            &["member", "editor", "approver"],
        ] {
            let p = who(me, claims);
            assert!(lists_expiry(&p, &mine), "{claims:?}: own items");
            assert!(!lists_expiry(&p, &Scope::Space), "{claims:?}: no space");
            assert!(!lists_expiry(&p, &theirs), "{claims:?}: never another's");
        }
        let admin = who(me, &["member", "admin"]);
        assert!(lists_expiry(&admin, &Scope::Space));
        assert!(lists_expiry(&admin, &mine));
        assert!(
            !lists_expiry(&admin, &theirs),
            "an admin never sees another user's items"
        );
    }

    #[test]
    fn tokens_without_a_person_or_restricted_see_nothing() {
        let me = Uuid::new_v4();
        let restricted = Principal::user(
            me,
            Arc::new(Perms::parse(&["member".to_owned(), "admin".to_owned()])),
            EndpointGrants::Only(BTreeSet::new()),
        );
        assert!(!lists_expiry(&restricted, &Scope::User(me)));
        assert!(!lists_expiry(&restricted, &Scope::Space));
        let space_token = Principal::space_token(Uuid::new_v4(), BTreeSet::new());
        assert!(!lists_expiry(&space_token, &Scope::Space));
        assert!(!lists_expiry(&space_token, &Scope::User(me)));
    }
}
