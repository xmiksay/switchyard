//! External apps, authorizations and instances (identity §1, §3; roadmap 2b).
//!
//! A definition carries only *what* (a service and its api_calls), never a token. An
//! [`Authorization`] carries *how* a token is obtained, and an [`Instance`] binds the two:
//! service + authorization (`None` = the `none` authorization) + a human-set `bound_origin` (I5).
//! A run mints short-lived tokens only when it uses an instance (`credential`).
//!
//! **I4.** A stored credential or client secret is a [`Secret`]: write-only from every surface.
//! The API reports `has_credential` / `has_client_secret`, a pack carries no authorization, and
//! the MCP control plane can only read the metadata.

use chrono::{DateTime, Utc};

use super::Scope;
use super::origin::Origin;
use super::slug::Slug;
use crate::secret::Secret;

/// The reserved slug of the built-in external app synthesised from `SY_OIDC_*` — the login IdP,
/// the only app a `delegated` authorization may use (roadmap 2b, R2b/O1).
pub const LOGIN_APP: &str = "login";

/// How switchyard authenticates to an external app's token endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientAuth {
    /// `client_secret_basic` with the sealed `client_secret`.
    Secret,
    /// A workload-identity assertion read from `SY_FEDERATED_TOKEN_FILE` (space apps only).
    Federated,
}

impl ClientAuth {
    pub fn as_str(self) -> &'static str {
        match self {
            ClientAuth::Secret => "secret",
            ClientAuth::Federated => "federated",
        }
    }
}

/// An OIDC client registration switchyard uses for `app` authorizations. The forge kinds,
/// `private_key_jwt` and the flow list are reserved for later phases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalApp {
    pub scope: Scope,
    pub slug: Slug,
    /// The IdP issuer; its discovery document names the token endpoint.
    pub issuer: url::Url,
    pub client_id: String,
    pub client_auth: ClientAuth,
    /// Write-only. On read: `Some` when one is stored. On write: `None` keeps the stored one.
    pub client_secret: Option<Secret>,
}

/// The delegated flows — both run against the login IdP on the caller's own token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DelegatedFlow {
    /// Entra ID on-behalf-of (`jwt-bearer`, `requested_token_use=on_behalf_of`).
    Obo,
    /// RFC 8693 token exchange.
    TokenExchange,
}

impl DelegatedFlow {
    pub fn as_str(self) -> &'static str {
        match self {
            DelegatedFlow::Obo => "obo",
            DelegatedFlow::TokenExchange => "token_exchange",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthorizationKind {
    /// On behalf of the caller; holds no token. Uses the built-in `login` app.
    Delegated(DelegatedFlow),
    /// The app's own identity: client credentials against `app`.
    App { app: Slug },
    /// A stored static token.
    Token,
}

impl AuthorizationKind {
    /// What a run's `run_calls.auth` records: `delegated/obo`, `app/client_credentials`, `token`.
    pub fn label(&self) -> String {
        match self {
            AuthorizationKind::Delegated(flow) => format!("delegated/{}", flow.as_str()),
            AuthorizationKind::App { .. } => "app/client_credentials".to_owned(),
            AuthorizationKind::Token => "token".to_owned(),
        }
    }

    /// `app` and `token` are application authorizations: the identity is not the caller's.
    pub fn is_application(&self) -> bool {
        !matches!(self, AuthorizationKind::Delegated(_))
    }
}

/// Where a request carries the credential (Rozhodnutí 5/O3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum CredentialPlacement {
    /// In the header `header_name`, rendered from `value_template`.
    #[default]
    Header,
    /// As a prefix of the request path, rendered from `value_template` (`/bot{token}`,
    /// Telegram) — `token` authorizations only. The recorded URL never carries it.
    PathPrefix,
}

impl CredentialPlacement {
    pub fn as_str(self) -> &'static str {
        match self {
            CredentialPlacement::Header => "header",
            CredentialPlacement::PathPrefix => "path_prefix",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "header" => Some(CredentialPlacement::Header),
            "path_prefix" => Some(CredentialPlacement::PathPrefix),
            _ => None,
        }
    }

    pub fn is_header(&self) -> bool {
        *self == CredentialPlacement::Header
    }

    /// Why an authorization of `kind` cannot carry its credential here with `template`: a path
    /// prefix is for `token` authorizations only and needs a valid prefix template.
    pub fn check(self, kind: &AuthorizationKind, template: &str) -> Option<&'static str> {
        if self.is_header() {
            return None;
        }
        if !matches!(kind, AuthorizationKind::Token) {
            return Some("only a token authorization may place its credential in the path");
        }
        Self::path_template_problem(template)
    }

    /// Why `template` cannot be a path prefix: it starts with `/`, holds `{token}` exactly once
    /// and nothing that would end the path (`?`, `#`).
    pub fn path_template_problem(template: &str) -> Option<&'static str> {
        if !template.starts_with('/') {
            return Some("a path prefix template starts with '/'");
        }
        if template.matches("{token}").count() != 1 {
            return Some("a path prefix template holds {token} exactly once");
        }
        if template.contains(['?', '#', ' ']) {
            return Some("a path prefix template holds no '?', '#' or space");
        }
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Authorization {
    pub scope: Scope,
    pub slug: Slug,
    pub kind: AuthorizationKind,
    /// The `token` value. Write-only, like [`ExternalApp::client_secret`].
    pub credential: Option<Secret>,
    /// The header the minted or stored token goes into, and its template (`{token}`).
    pub header_name: String,
    pub value_template: String,
    /// Header (the default) or path prefix (`token` only).
    pub placement: CredentialPlacement,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
}

/// Whether an authorization can be used right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthorizationStatus {
    Active,
    Expired,
    Revoked,
}

impl AuthorizationStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            AuthorizationStatus::Active => "active",
            AuthorizationStatus::Expired => "expired",
            AuthorizationStatus::Revoked => "revoked",
        }
    }
}

impl Authorization {
    pub fn status(&self, now: DateTime<Utc>) -> AuthorizationStatus {
        if self.revoked_at.is_some() {
            AuthorizationStatus::Revoked
        } else if self.expires_at.is_some_and(|at| at <= now) {
            AuthorizationStatus::Expired
        } else {
            AuthorizationStatus::Active
        }
    }
}

/// A service bound to an authorization. Its methods are the api_calls of its service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instance {
    pub scope: Scope,
    pub slug: Slug,
    /// `None`: the service was deleted under this personal instance (roadmap 2b) — it is
    /// *broken*, offers no methods, and a call to it fails `service_deleted`. Never `None` on
    /// a write: an instance is created or repaired by naming a service.
    pub service_slug: Option<Slug>,
    /// `None` is the `none` authorization: the instance sends no credential.
    pub authorization: Option<Slug>,
    /// The resource/scopes requested for a minted token (OBO, token exchange, client
    /// credentials).
    pub scopes: Vec<String>,
    /// RFC 8693 `audience`.
    pub audience: Option<String>,
    /// I5: human-set; `resolve` requires it to equal the service's origin.
    pub bound_origin: Origin,
}

impl Instance {
    /// Its service was deleted (see [`Self::service_slug`]).
    pub fn is_broken(&self) -> bool {
        self.service_slug.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auth(expires_at: Option<DateTime<Utc>>, revoked: bool) -> Authorization {
        Authorization {
            scope: Scope::Space,
            slug: "a".parse().unwrap(),
            kind: AuthorizationKind::Token,
            credential: None,
            header_name: "Authorization".into(),
            value_template: "Bearer {token}".into(),
            placement: CredentialPlacement::Header,
            expires_at,
            revoked_at: revoked.then(Utc::now),
        }
    }

    #[test]
    fn a_path_prefix_is_for_token_authorizations_only() {
        let app = AuthorizationKind::Delegated(DelegatedFlow::Obo);
        assert_eq!(CredentialPlacement::Header.check(&app, "x"), None);
        assert!(
            CredentialPlacement::PathPrefix
                .check(&app, "/bot{token}")
                .is_some()
        );
        let token = AuthorizationKind::Token;
        assert_eq!(
            CredentialPlacement::PathPrefix.check(&token, "/bot{token}"),
            None
        );
        assert!(
            CredentialPlacement::PathPrefix
                .check(&token, "bot")
                .is_some()
        );
    }

    #[test]
    fn a_path_prefix_template_is_one_leading_segment_with_the_token() {
        let p = CredentialPlacement::path_template_problem;
        assert_eq!(p("/bot{token}"), None);
        assert!(p("bot{token}").is_some());
        assert!(p("/bot").is_some());
        assert!(p("/{token}/{token}").is_some());
        assert!(p("/bot{token}?x=1").is_some());
    }

    #[test]
    fn status_prefers_revoked_then_expired() {
        let past = Utc::now() - chrono::Duration::seconds(1);
        let future = Utc::now() + chrono::Duration::hours(1);
        assert_eq!(
            auth(None, false).status(Utc::now()),
            AuthorizationStatus::Active
        );
        assert_eq!(
            auth(Some(future), false).status(Utc::now()),
            AuthorizationStatus::Active
        );
        assert_eq!(
            auth(Some(past), false).status(Utc::now()),
            AuthorizationStatus::Expired
        );
        assert_eq!(
            auth(Some(past), true).status(Utc::now()),
            AuthorizationStatus::Revoked
        );
    }

    #[test]
    fn labels_name_kind_and_flow() {
        assert_eq!(
            AuthorizationKind::Delegated(DelegatedFlow::Obo).label(),
            "delegated/obo"
        );
        assert_eq!(
            AuthorizationKind::App {
                app: "x".parse().unwrap()
            }
            .label(),
            "app/client_credentials"
        );
        assert!(!AuthorizationKind::Delegated(DelegatedFlow::TokenExchange).is_application());
        assert!(AuthorizationKind::Token.is_application());
    }
}
