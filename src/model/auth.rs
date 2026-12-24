//! How an outgoing request to a service is authenticated.
//!
//! A credential reaches a request from one of two places, named by [`CredentialSource`]: an
//! environment variable ([`CredentialSource::Env`], a space provider's shared credential — a user
//! never uses a process-wide one, identity §3), or the provider's own row
//! ([`CredentialSource::Stored`], a personal provider's own token). A stored value is sealed with
//! AES-256-GCM (`secret::Keyring`, AAD bound to its row), so a database dump alone yields nothing.
//!
//! **I4 is unchanged by this.** I4 is "a credential has no path to a `String` that reaches a
//! model-visible surface", not "a credential is never persisted": a [`crate::secret::Secret`]
//! loaded from a column has exactly the same shape as one loaded from the environment — no
//! `Display`, no `Serialize`, no `Deref` — and the one route toward an upstream is still
//! `Secret::into_header_value`. The read/write API never returns a stored value (it reports only
//! `has_stored_credential`), no control-plane MCP tool can read, create or modify an auth
//! provider or any credential (endpoint views expose only the provider slugs an endpoint is
//! scoped to), and a pack carries no auth providers at all, so sharing a pack never shares a
//! credential nor even the shape of one.

use super::Scope;
use super::origin::Origin;
use super::slug::Slug;

/// Where this provider's credential value comes from. An enum rather than two optional fields
/// so "an env key *and* a stored value" and "neither" are unrepresentable rather than merely
/// disallowed — the same reasoning as [`super::param::ParamLocation::Body`]'s inline pointer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CredentialSource {
    /// The value lives in the process environment under this variable name. The name itself is
    /// not secret; only what it points at is.
    Env(String),
    /// The value lives on this provider's own row. `None` means the row exists but nobody has
    /// set a value yet — what a fresh UI create or a `pack::import` produces, and a send-time
    /// [`crate::secret::CredError::MissingStoredCredential`] until an owner sets one.
    Stored(Option<crate::secret::Secret>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthKind {
    /// A static credential, resolved from `credential`, rendered into `value_template`, and
    /// written into the `header_name` header. `{token}` is replaced by the credential; a value
    /// with no placeholder is treated as a literal prefix, so `"Bearer {token}"` and `"Bearer "`
    /// render the same header.
    StaticHeader,
    /// A credential obtained and refreshed via OAuth2 client-credentials. Refreshed by a
    /// background task on a cached token, never inside a run — see plan note "OAuth token
    /// refresh happens outside the run".
    OAuth2ClientCredentials,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthProvider {
    /// Always the scope of `service_slug`'s service (enforced at write time). Only a space
    /// provider may name a `credential_env_key` (identity §3).
    pub scope: Scope,
    pub slug: Slug,
    pub service_slug: Slug,
    pub kind: AuthKind,
    /// Where the credential value comes from — an env var name, or the row itself.
    pub credential: CredentialSource,
    pub header_name: String,
    pub value_template: String,
    pub scopes: Vec<String>,
    pub token_url: Option<url::Url>,
    /// The one origin this provider's credential may be sent to. Human-set, never agent-set
    /// (I5) — `resolve/auth_bind.rs` asserts this matches the api_call's origin before a plan
    /// can bind the two together.
    pub bound_origin: Origin,
}
