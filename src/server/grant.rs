//! Grant refresh (identity §2 step 4, roadmap R2b/O3) for session and MCP grants: lazily, when a
//! session or an OAuth token is used after its grant's `access_expires_at`, switchyard refreshes
//! the IdP token and re-reads the permission claim from the new ID token.
//!
//! - `invalid_grant` deletes the grant, which ends the session or the MCP grant's OAuth tokens
//!   (`ON DELETE CASCADE`) and purges every token minted from it; so does a sealed refresh token
//!   that no longer opens (key rotated out, row tampered with).
//! - Anything transient (network, 5xx, discovery) keeps the grant and the snapshot, and retries
//!   a minute later; `SY_PERMS_TTL_HOURS` bounds how long that can go on.
//! - A response without a valid ID token rotates the refresh token but keeps the snapshot (R2b/O2).
//!
//! The row is held `FOR UPDATE` across the IdP call (`store::GrantStore::lock`), so concurrent
//! requests produce exactly one `/token` call — an IdP with refresh-token reuse detection would
//! otherwise revoke the whole family.
//!
//! [`GrantSubjectTokens`] is `credential::SubjectTokens` over the grants: a delegated
//! authorization's identity/T0 is the access token of a refresh, cached like any minted token.

use std::sync::Arc;

use anyhow::{Context, Result};
use async_trait::async_trait;
use chrono::{Duration, Utc};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use super::oidc::{self, RefreshError};
use super::state::AppState;
use crate::config::Config;
use crate::credential::{
    Delegation, DelegationError, IssuedToken, SourceKey, SubjectTokens, TokenCache, TokenKey,
};
use crate::model::LOGIN_APP;
use crate::secret::{Secret, SecretBackend};
use crate::store::{StoreError, Stores};

/// When the IdP does not say how long the access token lives.
const DEFAULT_EXPIRES_IN_SECS: i64 = 300;
/// How long a transient refresh failure waits before the next attempt.
const RETRY_AFTER_SECS: i64 = 60;

/// What a grant refresh needs, without the whole `AppState` (the minter, which `AppState` holds,
/// holds one of these).
#[derive(Clone)]
pub struct GrantCtx {
    pub stores: Stores,
    pub cfg: Arc<Config>,
    pub http: reqwest::Client,
    pub tokens: Arc<TokenCache>,
}

impl GrantCtx {
    pub fn from_state(state: &AppState) -> Self {
        Self {
            stores: state.stores(),
            cfg: Arc::clone(&state.cfg),
            http: state.http.clone(),
            tokens: Arc::clone(&state.tokens),
        }
    }

    /// Deletes a grant and forgets every token minted from it (logout, revoke, `invalid_grant`).
    pub async fn end_grant(&self, grant_id: Uuid) -> Result<()> {
        self.tokens.purge_grant(grant_id);
        self.stores
            .grant()
            .delete(grant_id)
            .await
            .context("deleting a grant")
    }
}

/// Outcome of one refresh attempt under the row lock.
enum Refreshed {
    /// Refreshed (or a concurrent request already did); the identity/T0 if the IdP returned one.
    Fresh(Option<(Secret, i64)>),
    /// Transient failure: the grant stays.
    Deferred,
    /// The grant is gone.
    Dead,
}

/// `Ok(false)` when the grant is gone (logged out, disabled, revoked, or `invalid_grant` just now)
/// and the caller must be refused; `Ok(true)` otherwise.
pub async fn ensure_fresh(state: &AppState, grant_id: Uuid) -> Result<bool> {
    ensure_fresh_with(&GrantCtx::from_state(state), grant_id).await
}

pub async fn ensure_fresh_with(ctx: &GrantCtx, grant_id: Uuid) -> Result<bool> {
    let Some(record) = ctx
        .stores
        .grant()
        .get(grant_id)
        .await
        .context("loading grant")?
    else {
        return Ok(false);
    };
    if record.access_expires_at > Utc::now() {
        return Ok(true);
    }
    Ok(!matches!(
        refresh(ctx, grant_id, false).await?,
        Refreshed::Dead
    ))
}

/// Refreshes grant `grant_id` under its row lock. With `force`, refreshes even when the access
/// token has not expired yet (a delegated call needs a identity/T0 the cache no longer holds).
async fn refresh(ctx: &GrantCtx, grant_id: Uuid, force: bool) -> Result<Refreshed> {
    // No provider configured any more: nothing to refresh against, the TTL decides.
    let Some(oidc_cfg) = &ctx.cfg.oidc else {
        return Ok(Refreshed::Fresh(None));
    };
    let grants = ctx.stores.grant();
    let lock = match grants.lock(grant_id).await {
        Ok(Some(lock)) => lock,
        Ok(None) => return Ok(Refreshed::Dead),
        Err(StoreError::Malformed(e)) => {
            tracing::warn!(%grant_id, error = %e, "grant refresh: sealed refresh token unreadable, ending the grant");
            ctx.end_grant(grant_id).await?;
            return Ok(Refreshed::Dead);
        }
        Err(e) => return Err(anyhow::Error::new(e).context("locking grant")),
    };
    if !force && lock.record.access_expires_at > Utc::now() {
        // A concurrent request refreshed it while we waited for the lock.
        return Ok(Refreshed::Fresh(None));
    }

    let retry_at = Utc::now() + Duration::seconds(RETRY_AFTER_SECS);
    let discovery = match oidc::discover(&ctx.http, &oidc_cfg.issuer).await {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!(error = %e, "grant refresh: discovery failed, keeping the grant");
            if !force {
                lock.defer(retry_at)
                    .await
                    .context("deferring grant refresh")?;
            }
            return Ok(Refreshed::Deferred);
        }
    };
    let tokens = match oidc::refresh(&ctx.http, &discovery, oidc_cfg, lock.refresh_token()).await {
        Ok(t) => t,
        Err(RefreshError::InvalidGrant) => {
            tracing::info!(%grant_id, "grant refresh: invalid_grant, ending the grant");
            ctx.tokens.purge_grant(grant_id);
            lock.delete().await.context("deleting a dead grant")?;
            return Ok(Refreshed::Dead);
        }
        Err(RefreshError::Transient(e)) => {
            tracing::warn!(error = %e, "grant refresh failed, keeping the grant");
            if !force {
                lock.defer(retry_at)
                    .await
                    .context("deferring grant refresh")?;
            }
            return Ok(Refreshed::Deferred);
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
        && let Err(e) = update_snapshot(&ctx.stores, user_id, &claims).await
    {
        tracing::warn!(%user_id, error = %e, "grant refresh: snapshot write failed, snapshot kept");
    }
    Ok(Refreshed::Fresh(
        tokens.access_token.map(|t| (t, expires_in)),
    ))
}

/// Replaces the snapshot — but only for the identity the grant belongs to.
async fn update_snapshot(stores: &Stores, user_id: Uuid, claims: &oidc::IdClaims) -> Result<()> {
    let users = stores.user();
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

/// `SubjectTokens` over session and MCP grants.
pub struct GrantSubjectTokens {
    ctx: GrantCtx,
}

impl GrantSubjectTokens {
    pub fn new(
        db: DatabaseConnection,
        cfg: Arc<Config>,
        secrets: Arc<dyn SecretBackend>,
        http: reqwest::Client,
        tokens: Arc<TokenCache>,
    ) -> Self {
        Self {
            ctx: GrantCtx {
                stores: Stores::new(db, secrets),
                cfg,
                http,
                tokens,
            },
        }
    }
}

/// The cache key a grant's identity/T0 lives under (`app = "login"`, R2b/T4).
fn t0_key(grant_id: Uuid, subject: &str) -> TokenKey {
    TokenKey {
        source: SourceKey::Grant(grant_id),
        subject: subject.to_owned(),
        app: LOGIN_APP.to_owned(),
        scope: "t0".to_owned(),
    }
}

#[async_trait]
impl SubjectTokens for GrantSubjectTokens {
    async fn is_live(&self, delegation: &Delegation) -> Result<bool, DelegationError> {
        match delegation {
            Delegation::None => Ok(false),
            Delegation::IdpToken { expires_at, .. } => Ok(*expires_at > Utc::now()),
            Delegation::Grant { grant_id, .. } => {
                let live = self
                    .ctx
                    .stores
                    .grant()
                    .get(*grant_id)
                    .await
                    .map_err(|e| DelegationError::Transient {
                        message: e.to_string(),
                    })?
                    .is_some();
                if !live {
                    self.ctx.tokens.purge_grant(*grant_id);
                }
                Ok(live)
            }
        }
    }

    async fn subject_token(&self, delegation: &Delegation) -> Result<Secret, DelegationError> {
        let (grant_id, subject) = match delegation {
            Delegation::None => return Err(DelegationError::NoUserAssertion),
            Delegation::IdpToken { token, .. } => return Ok(token.clone()),
            Delegation::Grant {
                grant_id, subject, ..
            } => (*grant_id, subject.as_str()),
        };
        self.ctx
            .tokens
            .get_or_mint(t0_key(grant_id, subject), || async {
                match refresh(&self.ctx, grant_id, true).await {
                    Ok(Refreshed::Fresh(Some((token, expires_in)))) => Ok(IssuedToken {
                        access_token: token,
                        expires_in: u64::try_from(expires_in).ok(),
                    }),
                    Ok(Refreshed::Fresh(None)) => Err(DelegationError::Transient {
                        message: "the IdP returned no access token for the grant".into(),
                    }),
                    Ok(Refreshed::Deferred) => Err(DelegationError::Transient {
                        message: "refreshing the caller's grant failed; try again".into(),
                    }),
                    Ok(Refreshed::Dead) => Err(DelegationError::DelegationExpired),
                    Err(e) => Err(DelegationError::Transient {
                        message: format!("{e:#}"),
                    }),
                }
            })
            .await
    }
}
