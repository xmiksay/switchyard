//! Token acquisition (identity §3, §4, §8): how a run turns an instance's authorization into a
//! short-lived token, without axum and without the store.
//!
//! - [`exchange::OAuthTokenEndpoint`] — a token endpoint: OBO, RFC 8693 token exchange, client
//!   credentials, over the OAuth form protocol. Concrete (Fáze H): a trait comes back with a
//!   second source (a GitHub-App installation token).
//! - [`SubjectTokens`] — the seam for the caller's own login-IdP access token (identity/T0) for a
//!   delegation, held by the server's grants (`server::grant`), so the runtime never depends on
//!   the server.
//! - [`jwks::JwksValidator`] — validating a raw login-IdP access token on `/mcp` (concrete too).
//!
//! **Delegation runs on the caller's token, never on anyone else's** (identity §1, §7). A
//! [`Delegation`] refers to the caller's grant or carries the raw token they presented; a run
//! records its subject, never the token (identity §4). There is no fallback from delegated to an
//! application identity (identity §3): a call without a user assertion fails `no_user_assertion`.

pub mod cache;
pub mod exchange;
pub mod jwks;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::Serialize;
use uuid::Uuid;

use crate::secret::Secret;

pub use cache::{SourceKey, TokenCache, TokenKey};

/// Which grant backs a delegation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantKind {
    /// The signed-in session's grant (a test run from the UI).
    Session,
    /// The MCP grant an OAuth access token was issued on.
    Mcp,
}

/// Whose identity a delegated instance acts as. Never a token from a grant — only a reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Delegation {
    /// A service token, the CLI, a password user: no user assertion.
    None,
    Grant {
        grant_id: Uuid,
        kind: GrantKind,
        user_id: Uuid,
        subject: String,
    },
    /// A raw login-IdP access token presented on `/mcp` (short-lived, its own lifetime).
    IdpToken {
        token: Secret,
        token_hash: [u8; 32],
        subject: String,
        user_id: Uuid,
        expires_at: DateTime<Utc>,
    },
}

impl Delegation {
    /// `runs.delegation`.
    pub fn kind_str(&self) -> Option<&'static str> {
        match self {
            Delegation::None => None,
            Delegation::Grant {
                kind: GrantKind::Session,
                ..
            } => Some("session"),
            Delegation::Grant {
                kind: GrantKind::Mcp,
                ..
            } => Some("mcp"),
            Delegation::IdpToken { .. } => Some("idp_token"),
        }
    }

    /// `runs.delegation_subject`: the IdP subject, never the token.
    pub fn subject(&self) -> Option<&str> {
        match self {
            Delegation::None => None,
            Delegation::Grant { subject, .. } | Delegation::IdpToken { subject, .. } => {
                Some(subject)
            }
        }
    }
}

/// Model-visible (a run's `errors[]`, a script's `Err`), so typed and `Serialize`; never a token
/// and never an IdP response body beyond its `error` code and `claims` challenge. The `kind` tags
/// are a stable contract (identity §9).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DelegationError {
    #[error("this call has no user assertion to delegate (a service token or the CLI)")]
    NoUserAssertion,
    #[error("the caller's delegation has ended (signed out, revoked or expired); sign in again")]
    DelegationExpired,
    #[error("the identity provider requires interaction (sign in again)")]
    InteractionRequired { claims: Option<String> },
    #[error("the identity provider has no consent for {scope:?} on {app:?}")]
    ConsentRequired { app: String, scope: String },
    #[error("authorization {authorization:?} has expired")]
    AuthorizationExpired { authorization: String },
    #[error("authorization {authorization:?} has been revoked")]
    AuthorizationRevoked { authorization: String },
    #[error("authorization {authorization:?} has no credential set")]
    AuthorizationMissingCredential { authorization: String },
    #[error("delegated authorizations need the login IdP (SY_OIDC_*) to be configured")]
    LoginNotConfigured,
    #[error("obtaining a token failed: {message}")]
    Transient { message: String },
}

impl DelegationError {
    /// Its `kind` tag — wildcard-free, so a new variant does not compile without one.
    pub fn kind(&self) -> &'static str {
        use DelegationError::*;
        match self {
            NoUserAssertion => "no_user_assertion",
            DelegationExpired => "delegation_expired",
            InteractionRequired { .. } => "interaction_required",
            ConsentRequired { .. } => "consent_required",
            AuthorizationExpired { .. } => "authorization_expired",
            AuthorizationRevoked { .. } => "authorization_revoked",
            AuthorizationMissingCredential { .. } => "authorization_missing_credential",
            LoginNotConfigured => "login_not_configured",
            Transient { .. } => "transient",
        }
    }
}

/// A token a token endpoint issued. The token stays a [`Secret`].
#[derive(Debug, Clone)]
pub struct IssuedToken {
    pub access_token: Secret,
    pub expires_in: Option<u64>,
}

/// The caller's own login-IdP access token (identity/T0, `aud` = switchyard) for `delegation`.
#[async_trait]
pub trait SubjectTokens: Send + Sync {
    /// Whether the delegation is still live — checked before any cached token is used, so a
    /// logout, a revoked MCP grant or `user disable` (even from another process) stops it.
    async fn is_live(&self, delegation: &Delegation) -> Result<bool, DelegationError>;

    /// identity/T0: from the cache, or by refreshing the grant under its row lock.
    async fn subject_token(&self, delegation: &Delegation) -> Result<Secret, DelegationError>;
}

/// How a client authenticates to a token endpoint.
#[derive(Debug, Clone)]
pub enum ClientCredentials {
    /// `client_secret_basic`.
    Secret { client_id: String, secret: Secret },
    /// `client_assertion` from a projected workload-identity token file.
    Federated {
        client_id: String,
        assertion_file: std::path::PathBuf,
    },
}

/// One token request.
#[derive(Debug, Clone)]
pub enum TokenGrant {
    /// Entra on-behalf-of: `jwt-bearer` + `requested_token_use=on_behalf_of`.
    Obo {
        assertion: Secret,
        scope: String,
    },
    /// RFC 8693.
    TokenExchange {
        subject_token: Secret,
        audience: Option<String>,
        scope: String,
    },
    ClientCredentials {
        scope: String,
    },
}

/// Why a token endpoint said no. Mapped onto [`DelegationError`] by the caller, which knows the
/// app and scope.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExchangeError {
    #[error("invalid_grant")]
    InvalidGrant,
    #[error("interaction_required")]
    InteractionRequired { claims: Option<String> },
    #[error("consent_required")]
    ConsentRequired,
    #[error("{0}")]
    Other(String),
}
