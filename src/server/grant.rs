//! Session grant refresh (identity §2 step 4, roadmap O3): lazily, when a session is used after
//! its grant's `access_expires_at`, switchyard refreshes the IdP token and re-reads the
//! permission claim from the new ID token.
//!
//! - `invalid_grant` deletes the grant, which ends the session (`ON DELETE CASCADE`); so does a
//!   sealed refresh token that no longer opens (key rotated out, row tampered with).
//! - Anything transient (network, 5xx, discovery) keeps the session and the snapshot, and retries
//!   a minute later; `SY_PERMS_TTL_HOURS` bounds how long that can go on.
//! - A response without a valid ID token rotates the refresh token but keeps the snapshot (O2).
//!
//! The row is held `FOR UPDATE` across the IdP call (`store::GrantStore::lock`), so concurrent
//! requests produce exactly one `/token` call — an IdP with refresh-token reuse detection would
//! otherwise revoke the whole family.

use anyhow::{Context, Result};
use chrono::{Duration, Utc};
use uuid::Uuid;

use super::oidc::{self, RefreshError};
use super::state::AppState;
use crate::store::StoreError;

/// When the IdP does not say how long the access token lives.
const DEFAULT_EXPIRES_IN_SECS: i64 = 300;
/// How long a transient refresh failure waits before the next attempt.
const RETRY_AFTER_SECS: i64 = 60;

/// `Ok(false)` when the grant is gone (logged out, disabled, or `invalid_grant` just now) and the
/// session must be refused; `Ok(true)` otherwise.
pub async fn ensure_fresh(state: &AppState, grant_id: Uuid) -> Result<bool> {
    let grants = state.stores().grant();
    let Some(record) = grants.get(grant_id).await.context("loading grant")? else {
        return Ok(false);
    };
    if record.access_expires_at > Utc::now() {
        return Ok(true);
    }
    // No provider configured any more: nothing to refresh against, the TTL decides.
    let Some(oidc_cfg) = &state.cfg.oidc else {
        return Ok(true);
    };
    let lock = match grants.lock(grant_id).await {
        Ok(Some(lock)) => lock,
        Ok(None) => return Ok(false),
        // A refresh token that no longer opens (its kid left SY_SECRET_KEYS, or the row was
        // tampered with) can never be refreshed: end the session cleanly instead of failing
        // every request on it until the session TTL runs out.
        Err(StoreError::Malformed(e)) => {
            tracing::warn!(%grant_id, error = %e, "grant refresh: sealed refresh token unreadable, ending the session");
            grants
                .delete(grant_id)
                .await
                .context("deleting an unreadable grant")?;
            return Ok(false);
        }
        Err(e) => return Err(anyhow::Error::new(e).context("locking grant")),
    };
    if lock.record.access_expires_at > Utc::now() {
        // A concurrent request refreshed it while we waited for the lock.
        return Ok(true);
    }

    let retry_at = Utc::now() + Duration::seconds(RETRY_AFTER_SECS);
    let discovery = match oidc::discover(&state.http, &oidc_cfg.issuer).await {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!(error = %e, "grant refresh: discovery failed, keeping the session");
            lock.defer(retry_at)
                .await
                .context("deferring grant refresh")?;
            return Ok(true);
        }
    };
    let tokens = match oidc::refresh(&state.http, &discovery, oidc_cfg, lock.refresh_token()).await
    {
        Ok(t) => t,
        Err(RefreshError::InvalidGrant) => {
            tracing::info!(%grant_id, "grant refresh: invalid_grant, ending the session");
            lock.delete().await.context("deleting a dead grant")?;
            return Ok(false);
        }
        Err(RefreshError::Transient(e)) => {
            tracing::warn!(error = %e, "grant refresh failed, keeping the session");
            lock.defer(retry_at)
                .await
                .context("deferring grant refresh")?;
            return Ok(true);
        }
    };

    let user_id = lock.record.user_id;
    let claims = match &tokens.id_token {
        Some(raw) => match oidc::decode_id_token(raw, oidc_cfg, None) {
            Ok(claims) => Some(claims),
            Err(e) => {
                tracing::warn!(error = %e, "grant refresh: id_token rejected, snapshot kept");
                None
            }
        },
        None => {
            tracing::info!("grant refresh: no id_token in the response, snapshot kept");
            None
        }
    };
    let expires_in = tokens
        .expires_in
        .and_then(|s| i64::try_from(s).ok())
        .unwrap_or(DEFAULT_EXPIRES_IN_SECS);
    // The IdP has already rotated the refresh token: persist it before anything else can fail,
    // or a transient snapshot write error would strand the old, now-invalid token in `grants`.
    lock.rotate(
        tokens.refresh_token,
        Utc::now() + Duration::seconds(expires_in),
    )
    .await
    .context("storing the refreshed grant")?;
    if let Some(claims) = claims
        && let Err(e) = update_snapshot(state, user_id, &claims).await
    {
        tracing::warn!(%user_id, error = %e, "grant refresh: snapshot write failed, snapshot kept");
    }
    Ok(true)
}

/// Replaces the snapshot — but only for the identity the grant belongs to.
async fn update_snapshot(state: &AppState, user_id: Uuid, claims: &oidc::IdClaims) -> Result<()> {
    let users = state.stores().user();
    let Some(user) = users.get_by_id(user_id).await.context("loading user")? else {
        return Ok(());
    };
    if user.oidc_subject.as_deref() != Some(claims.subject.as_str()) {
        tracing::warn!(%user_id, "grant refresh: id_token sub does not match, snapshot kept");
        return Ok(());
    }
    users
        .set_permissions(user_id, &claims.perms)
        .await
        .context("storing the refreshed permission snapshot")
}
