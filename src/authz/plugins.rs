//! Plugins (roadmap Fáze 5): who sees the catalog and who installs, configures and uninstalls.
//! A plugin carries authorizations and hooks, so changing one is `admin`'s alone (identity §3) —
//! and a signed-in person's: the CLI's `plugin install` goes through `plugin::apply` directly.
//! Everyone else is answered as if the route did not exist (`404`).

use super::{Denied, Principal, Role};

/// Reading the catalog, an installed plugin and the presets: every `member`.
pub fn can_read_plugins(caller: &Principal) -> Result<(), Denied> {
    if caller.is_cli() || caller.perms.has(Role::Member) {
        Ok(())
    } else {
        Err(Denied::NotFound)
    }
}

/// Applying (install, update, configure) and uninstalling: `admin`, as a person.
pub fn can_manage_plugins(caller: &Principal) -> Result<uuid::Uuid, Denied> {
    match caller.user_id() {
        Some(id) if caller.perms.has(Role::Admin) => Ok(id),
        _ => Err(Denied::NotFound),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use uuid::Uuid;

    use super::*;
    use crate::authz::{EndpointGrants, Perms};

    fn who(claims: &[&str]) -> Principal {
        let claims: Vec<String> = claims.iter().map(|c| (*c).to_owned()).collect();
        Principal::user(
            Uuid::new_v4(),
            Arc::new(Perms::parse(&claims)),
            EndpointGrants::All,
        )
    }

    #[test]
    fn only_an_admin_manages_and_every_member_reads() {
        let matrix: [(&[&str], bool, bool); 6] = [
            (&[], false, false),
            (&["member"], true, false),
            (&["member", "editor"], true, false),
            (&["member", "approver"], true, false),
            (&["member", "endpoint.github.call"], true, false),
            (&["member", "admin"], true, true),
        ];
        for (claims, read, manage) in matrix {
            let p = who(claims);
            assert_eq!(can_read_plugins(&p).is_ok(), read, "{claims:?}");
            assert_eq!(can_manage_plugins(&p).is_ok(), manage, "{claims:?}");
            if !manage {
                assert_eq!(can_manage_plugins(&p), Err(Denied::NotFound));
            }
        }
        assert!(
            can_manage_plugins(&Principal::cli()).is_err(),
            "the CLI has no person"
        );
        assert!(can_read_plugins(&Principal::cli()).is_ok());
    }
}
