//! The account gate and browser sessions.
//!
//! [`load_principal`] is the **one place** that decides whether a user may act at all, for every
//! entry point (session, OAuth token, service token): the account exists, is not disabled, its
//! permission snapshot carries `member` (design §3: no `member`, no login) and — for an OIDC
//! account — the snapshot is younger than `SY_PERMS_TTL_HOURS`. A password account's list is
//! stored locally and authoritative, so it has no TTL; but with `SY_PASSWORD_LOGIN` off a password
//! account is inert — refused like a disabled one, whatever session or token it already holds.

use std::sync::Arc;

use anyhow::{Context, Result};
use chrono::Utc;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::authz::{EndpointGrants, Perms, Principal, Role};
use crate::config::Config;
use crate::credential::{Delegation, GrantKind};
use crate::store::{SessionStore, Stores, UserRecord};

use super::identity::{Caller, CallerKind};
use super::state::AppState;

/// Whether `user` passes the gate right now, and with which permissions.
pub fn gate(
    user: &UserRecord,
    perms_ttl: std::time::Duration,
    password_login: bool,
) -> Option<Perms> {
    if user.disabled_at.is_some() || (user.has_password && !password_login) {
        return None;
    }
    if user.oidc_issuer.is_some() {
        let fresh = user.permissions_updated_at.is_some_and(|at| {
            // A TTL past chrono's last date never expires (and must not panic).
            chrono::Duration::from_std(perms_ttl).is_ok_and(|ttl| {
                at.checked_add_signed(ttl)
                    .is_none_or(|end| end > Utc::now())
            })
        });
        if !fresh {
            return None;
        }
    }
    let perms = Perms::parse(&user.permissions);
    perms.has(Role::Member).then_some(perms)
}

/// The gate for a raw login-IdP access token (2b): the account exists, is not disabled, is not
/// an inert password account, and the *token's own* claim holds `member`. No snapshot TTL and no
/// snapshot write — permissions come from the token, per request (R2b/T8).
pub fn gate_idp(user: &UserRecord, token_perms: &[String], password_login: bool) -> Option<Perms> {
    if user.disabled_at.is_some() || (user.has_password && !password_login) {
        return None;
    }
    let perms = Perms::parse(token_perms);
    perms.has(Role::Member).then_some(perms)
}

/// Loads `user_id` through [`gate`]. `Ok(None)` for a missing, disabled, expired, non-member or
/// (password login off) password account alike.
pub async fn load_principal(
    stores: &Stores,
    cfg: &Config,
    user_id: Uuid,
    grants: EndpointGrants,
) -> Result<Option<Principal>> {
    let Some(user) = stores
        .user()
        .get_by_id(user_id)
        .await
        .context("loading the user")?
    else {
        return Ok(None);
    };
    Ok(gate(&user, cfg.perms_ttl, cfg.password_login)
        .map(|perms| Principal::user(user.id, Arc::new(perms), grants)))
}

/// Creates a session for `user_id` (bound to `grant_id` for an OIDC login) and returns the
/// plaintext cookie value. Only its hash is stored.
pub async fn create_session(
    db: &DatabaseConnection,
    user_id: Uuid,
    grant_id: Option<Uuid>,
    ttl: std::time::Duration,
) -> Result<String> {
    let plaintext = super::auth::new_token();
    let ttl = chrono::Duration::from_std(ttl).context("session TTL out of range")?;
    SessionStore::new(db.clone())
        .create(&plaintext, user_id, grant_id, Utc::now() + ttl)
        .await
        .context("creating session")?;
    Ok(plaintext)
}

/// Resolves a session cookie to its [`Caller`]: the session exists and has not expired, its
/// grant (if any) is still alive — refreshed first when its access token has expired — and the
/// user passes the gate. `Ok(None)` covers every refusal alike.
pub async fn resolve_session(state: &AppState, plaintext: &str) -> Result<Option<Caller>> {
    let stores = state.stores();
    let Some(session) = stores
        .session()
        .resolve(plaintext)
        .await
        .context("resolving session")?
    else {
        return Ok(None);
    };
    if let Some(grant_id) = session.grant_id
        && !super::grant::ensure_fresh(state, grant_id).await?
    {
        return Ok(None);
    }
    let Some(principal) =
        load_principal(&stores, &state.cfg, session.user_id, EndpointGrants::All).await?
    else {
        return Ok(None);
    };
    let caller = Caller::new(CallerKind::Session, principal);
    // A session from an OIDC login delegates through its grant (a test run from the UI).
    let delegation = match session.grant_id {
        Some(grant_id) => session_delegation(&stores, grant_id, session.user_id).await?,
        None => Delegation::None,
    };
    Ok(Some(caller.with_delegation(delegation)))
}

/// A grant as a [`Delegation`]: only a reference and the subject, never its token.
pub(crate) async fn grant_delegation(
    stores: &Stores,
    grant_id: Uuid,
    user_id: Uuid,
    kind: GrantKind,
) -> Result<Delegation> {
    let subject = stores
        .user()
        .get_by_id(user_id)
        .await
        .context("loading the grant's user")?
        .and_then(|u| u.oidc_subject)
        .unwrap_or_default();
    Ok(Delegation::Grant {
        grant_id,
        kind,
        user_id,
        subject,
    })
}

async fn session_delegation(stores: &Stores, grant_id: Uuid, user_id: Uuid) -> Result<Delegation> {
    grant_delegation(stores, grant_id, user_id, GrantKind::Session).await
}

/// Logout: the session and its grant both go, and every token minted from the grant. Idempotent.
pub async fn delete_session(state: &AppState, plaintext: &str) -> Result<()> {
    let stores = state.stores();
    let sessions = stores.session();
    if let Some(grant_id) = sessions.grant_of(plaintext).await.context("logout")? {
        state.tokens.purge_grant(grant_id);
        stores.grant().delete(grant_id).await.context("logout")?;
    }
    sessions
        .delete(plaintext)
        .await
        .context("deleting session")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn user(perms: &[&str], oidc: bool, age_hours: i64) -> UserRecord {
        UserRecord {
            id: Uuid::new_v4(),
            email: Some("u@example.com".into()),
            display_name: None,
            has_password: !oidc,
            oidc_issuer: oidc.then(|| "https://idp".into()),
            oidc_subject: oidc.then(|| "sub".into()),
            permissions: perms.iter().map(|s| s.to_string()).collect(),
            permissions_updated_at: Some(Utc::now() - chrono::Duration::hours(age_hours)),
            disabled_at: None,
            created_at: Utc::now(),
        }
    }

    const WEEK: Duration = Duration::from_secs(7 * 24 * 3600);

    #[test]
    fn member_is_required() {
        assert!(gate(&user(&["member"], true, 0), WEEK, true).is_some());
        assert!(gate(&user(&["admin"], true, 0), WEEK, true).is_none());
        assert!(gate(&user(&[], false, 0), WEEK, true).is_none());
    }

    #[test]
    fn a_disabled_account_never_passes() {
        let mut u = user(&["member", "admin"], false, 0);
        u.disabled_at = Some(Utc::now());
        assert!(gate(&u, WEEK, true).is_none());
    }

    #[test]
    fn an_oidc_snapshot_expires_after_the_ttl_but_a_local_list_does_not() {
        assert!(gate(&user(&["member"], true, 24 * 7 + 1), WEEK, true).is_none());
        assert!(gate(&user(&["member"], true, 24 * 7 - 1), WEEK, true).is_some());
        assert!(gate(&user(&["member"], false, 24 * 365), WEEK, true).is_some());
        let mut never = user(&["member"], true, 0);
        never.permissions_updated_at = None;
        assert!(gate(&never, WEEK, true).is_none());
    }

    #[test]
    fn a_password_account_is_inert_without_password_login() {
        let password = user(&["member", "admin"], false, 0);
        assert!(gate(&password, WEEK, false).is_none());
        assert!(gate(&password, WEEK, true).is_some());
        assert!(gate(&user(&["member"], true, 0), WEEK, false).is_some());
    }
}
