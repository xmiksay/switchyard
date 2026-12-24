//! MCP authentication and the session-cookie plumbing the browser login path
//! ([`super::login`]) builds on.
//!
//! A `/mcp` request carries `Authorization: Bearer <token>`. [`authenticate_mcp`] tries an
//! OAuth 2.1 access token first ([`crate::server::oauth`]'s token endpoint is what mints
//! these) and falls back to the service-token store (which already rejects a revoked or
//! expired row — see [`crate::store::ServiceTokenStore::resolve`]); either failing, it
//! returns a [`BearerChallenge`]: the caller (`server::mcp::unauthorized`) turns that
//! into a `401` carrying `WWW-Authenticate: Bearer resource_metadata="…"`, the RFC 9728 discovery
//! hook an OAuth-aware MCP client follows to find the authorization server.
//!
//! **Endpoint grants.** Alongside the resolved [`Caller`], [`authenticate_mcp`] returns the
//! set of endpoint slugs that credential is restricted to (`ServiceTokenRecord::endpoints`,
//! `store::service_token`'s own doc) — empty means unrestricted, which is what every non-
//! service-token credential gets (a session, the CLI, or an OAuth access token stands in for
//! its granting user's full session, not for a narrower token row). This travels as a plain
//! `BTreeSet<Slug>` rather than a `Caller` field: `Caller` is resolved from a session cookie
//! by its own `FromRequestParts` impl (`server::identity`) with no notion of a request's
//! target endpoint, so there is nowhere on it to hang a per-request restriction — the caller
//! (`server::mcp::resolve_plan`) is the one place that has both this set and the endpoint
//! slug being requested, and is where the restriction is actually enforced.
//!
//! **Two hashing schemes, deliberately not shared:** [`hash_token`] is sha256
//! ([`crate::store::sha256_hex`]) — right for a service token or session cookie, both
//! 256-bit CSPRNG output ([`new_token`]) with no human-guessable structure, so a fast hash
//! costs an attacker exactly as much as it costs us. Human-chosen *passwords* go through
//! `argon2id` instead ([`crate::store::user`]) precisely because they don't have that
//! entropy floor — a KDF is what makes an offline guess expensive when the input space is
//! small. Putting a KDF on every MCP call would tax every request for a property tokens
//! already have for free.
//!
//! [`create_session`]/[`resolve_session`]/[`delete_session`] are thin wrappers over
//! [`crate::store::SessionStore`], which is where the queries live.

use std::collections::BTreeSet;

use axum::http::{HeaderMap, header};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::Utc;
use rand::RngCore;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use anyhow::{Context, Result};

use crate::config::Config;
use crate::model::Slug;
use crate::store::OauthStore;
use crate::store::ServiceTokenStore;
use crate::store::UserStore;

use crate::store::SessionStore;

use super::identity::{Caller, CallerKind};

/// Name of the browser session cookie set by [`super::login::post_login`].
pub const SESSION_COOKIE_NAME: &str = "sy_session";

/// A `401` bearer challenge: the `WWW-Authenticate` value pointing an MCP client at the
/// protected-resource metadata so it can discover OAuth. Plain data — building the actual
/// HTTP response is `server::mcp::unauthorized`'s job.
pub struct BearerChallenge {
    pub www_authenticate: String,
}

/// Which endpoints a caller may reach.
///
/// Deliberately an enum rather than a `BTreeSet` where empty means "all". Those are different
/// things and conflating them is a privilege escalation: a token granted exactly one endpoint has
/// its grant rows cascaded away when that endpoint is deleted, and under the empty-means-all
/// reading it would silently widen to *every* endpoint as a side effect of an unrelated edit.
/// `Only(empty)` reaches nothing, which is the safe reading, and this shape makes the unsafe one
/// impossible to write by accident.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EndpointGrants {
    All,
    Only(BTreeSet<Slug>),
}

impl EndpointGrants {
    pub fn allows(&self, slug: &Slug) -> bool {
        match self {
            Self::All => true,
            Self::Only(allowed) => allowed.contains(slug),
        }
    }
}

/// The result of resolving a bearer credential against `/mcp`: who is calling, which endpoints
/// (`/mcp/{slug}`) they may reach, and whether they may reach the control plane (bare `/mcp`,
/// `server::mcp::control`) at all. Bundled into one struct — rather than a growing tuple — now
/// that there are two independent capabilities to carry alongside [`Caller`].
#[derive(Debug)]
pub struct ResolvedCredential {
    pub caller: Caller,
    pub endpoint_grants: EndpointGrants,
    /// Whether this credential may reach `server::mcp::control`.
    ///
    /// An OAuth caller always may; a static token may only when minted with
    /// `ServiceTokenRecord::control_plane`. That asymmetry is the point rather than an
    /// inconsistency: OAuth is a browser sign-in by a specific person, short-lived and revocable
    /// at the provider, so it already carries everything that user can do. A service token is a
    /// long-lived secret sitting in a config file somewhere, and *that* is the thing worth
    /// narrowing — which is what the flag, defaulting to false, does.
    ///
    /// Turning it round would mean the browser-authenticated human is refused while a pasted
    /// token file is allowed, which is backwards.
    pub control_plane: bool,
}

/// Resolve the caller behind an MCP request: an OAuth 2.1 access token first, then a static
/// service token. No credential, or a credential that fails to resolve against either store, all
/// come back as the same [`BearerChallenge`] — a caller must not be able to tell "missing" from
/// "invalid" from the response shape alone.
///
/// Returns a [`ResolvedCredential`] — see its own doc for why [`EndpointGrants`] and
/// `control_plane` travel separately from [`Caller`] itself.
pub async fn authenticate_mcp(
    db: &DatabaseConnection,
    cfg: &Config,
    headers: &HeaderMap,
) -> std::result::Result<ResolvedCredential, BearerChallenge> {
    let Some(token) = bearer_token(headers) else {
        return Err(challenge(cfg));
    };

    if let Some(caller) = oauth_caller(db, token).await {
        // A person acting as themselves, not a narrowed credential: every endpoint they own, and
        // the control plane. See `ResolvedCredential::control_plane` for why a signed-in human
        // needs no opt-in where a static token does.
        return Ok(ResolvedCredential {
            caller,
            endpoint_grants: EndpointGrants::All,
            control_plane: true,
        });
    }

    let store = ServiceTokenStore::new(db.clone());
    match store.resolve(token).await {
        Ok(Some(record)) => {
            let caller = Caller::from_service_token(&record);
            let endpoint_grants = if record.restricted {
                EndpointGrants::Only(record.endpoints.clone())
            } else {
                EndpointGrants::All
            };
            Ok(ResolvedCredential {
                caller,
                endpoint_grants,
                control_plane: record.control_plane,
            })
        }
        Ok(None) => Err(challenge(cfg)),
        Err(e) => {
            // Fail closed: a store error resolving the token is not evidence the token is
            // valid, so it must not be treated any more favourably than "not found".
            tracing::error!(error = %e, "authenticate_mcp: service token lookup failed");
            Err(challenge(cfg))
        }
    }
}

/// Resolves an OAuth access token (`server::oauth`'s token endpoint) to its granting user,
/// via [`Caller::from_oauth_user`] — this system's OAuth grant is one coarse `mcp` scope, not a
/// narrower delegation, so an OAuth-authenticated caller can do exactly what that user's
/// browser session could, even though the resolved [`CallerKind`] is `Oauth`, not `Session`
/// (see that variant's own doc — the audit log wants the two distinguishable even though
/// authorization treats them identically). `None` covers "not an OAuth token", "revoked/expired"
/// and "the granting user has since been deleted" alike, so the caller falls through to the
/// service-token branch indistinguishably; a store error fails closed (logged, then `None`)
/// rather than being treated as "not an OAuth token".
async fn oauth_caller(db: &DatabaseConnection, token: &str) -> Option<Caller> {
    let record = match OauthStore::new(db.clone())
        .resolve_access_token(token)
        .await
    {
        Ok(record) => record?,
        Err(e) => {
            tracing::error!(error = %e, "authenticate_mcp: oauth access token lookup failed");
            return None;
        }
    };
    match UserStore::new(db.clone()).get_by_id(record.user_id).await {
        Ok(Some(user)) => Some(Caller::from_oauth_user(&user)),
        Ok(None) => None,
        Err(e) => {
            tracing::error!(error = %e, "authenticate_mcp: oauth token's user lookup failed");
            None
        }
    }
}

fn challenge(cfg: &Config) -> BearerChallenge {
    BearerChallenge {
        www_authenticate: format!(
            "Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource\"",
            cfg.base_url
        ),
    }
}

/// Extracts the token from `Authorization: Bearer <token>`, case-insensitively on the
/// scheme (RFC 6750 doesn't require clients to get the case right and several don't).
fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token)
}

/// Finds `name`'s value in a raw `Cookie` header (`"a=1; b=2"`). Used for both the session
/// cookie (browser login) and, once C11 wires it up, nowhere else — there is exactly one
/// cookie this crate sets or reads.
pub fn cookie_value<'a>(cookie_header: &'a str, name: &str) -> Option<&'a str> {
    cookie_header.split(';').find_map(|pair| {
        let (k, v) = pair.trim().split_once('=')?;
        (k == name).then_some(v)
    })
}

/// A random, unguessable opaque token: 256 bits from the OS CSPRNG, base64url-encoded with
/// no padding. Used for both service tokens (via the CLI, `store::service_token`) and
/// session cookies (here) — the same "opaque, high-entropy, server-generated" shape either
/// way, just hashed into a different table.
pub fn new_token() -> String {
    let mut raw = [0u8; 32];
    rand::rng().fill_bytes(&mut raw);
    URL_SAFE_NO_PAD.encode(raw)
}

/// Lowercase hex sha256 of `token` — delegates to [`crate::store::sha256_hex`] so a session
/// cookie and a service token are hashed identically at rest; see the module doc for why
/// sha256 (not argon2) is the right choice for both.
pub fn hash_token(token: &str) -> String {
    crate::store::sha256_hex(token.as_bytes())
}

/// Creates a session for `user_id` and returns the plaintext cookie value. Only its hash is
/// stored; see [`crate::store::SessionStore`].
pub async fn create_session(
    db: &DatabaseConnection,
    user_id: Uuid,
    ttl: std::time::Duration,
) -> Result<String> {
    let plaintext = new_token();
    let ttl = chrono::Duration::from_std(ttl).context("session TTL out of range")?;
    SessionStore::new(db.clone())
        .create(&plaintext, user_id, Utc::now() + ttl)
        .await
        .context("creating session")?;
    Ok(plaintext)
}

/// Resolves a caller-presented session cookie value to its [`Caller`]. `Ok(None)` covers "no
/// such session", "expired" and "the user has since been deleted" alike — a caller must not be
/// able to tell those apart.
pub async fn resolve_session(db: &DatabaseConnection, plaintext: &str) -> Result<Option<Caller>> {
    let found = SessionStore::new(db.clone())
        .resolve(plaintext)
        .await
        .context("resolving session")?;
    Ok(found.map(|u| Caller {
        kind: CallerKind::Session,
        id: u.user_id,
    }))
}

/// Logout. Deleting a session that is already gone is not an error — logout is idempotent.
pub async fn delete_session(db: &DatabaseConnection, plaintext: &str) -> Result<()> {
    SessionStore::new(db.clone())
        .delete(plaintext)
        .await
        .context("deleting session")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn cfg() -> Config {
        Config {
            database_url: String::new(),
            host: "127.0.0.1".into(),
            port: 8080,
            base_url: "http://h:8080".into(),
            seed_email: None,
            seed_password: None,
            run_retention_days: 30,
            allow_loopback_upstream: false,
            session_ttl: std::time::Duration::from_secs(3600),
            max_request_bytes: 1024 * 1024,
            state: crate::model::StateLimits::default(),
            oidc: None,
        }
    }

    #[test]
    fn challenge_points_at_protected_resource_metadata() {
        let c = challenge(&cfg());
        assert_eq!(
            c.www_authenticate,
            r#"Bearer resource_metadata="http://h:8080/.well-known/oauth-protected-resource""#
        );
    }

    #[test]
    fn bearer_token_extracts_case_insensitively() {
        let mut h = HeaderMap::new();
        h.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer abc123"),
        );
        assert_eq!(bearer_token(&h), Some("abc123"));

        let mut h2 = HeaderMap::new();
        h2.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("bearer xyz"),
        );
        assert_eq!(bearer_token(&h2), Some("xyz"));
    }

    #[test]
    fn bearer_token_rejects_other_schemes_and_missing_header() {
        let h = HeaderMap::new();
        assert_eq!(bearer_token(&h), None);

        let mut h2 = HeaderMap::new();
        h2.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Basic abc123"),
        );
        assert_eq!(bearer_token(&h2), None);
    }

    #[test]
    fn cookie_value_finds_a_named_cookie_among_several() {
        let raw = "sy_session=tok123; other=val; third=x";
        assert_eq!(cookie_value(raw, "sy_session"), Some("tok123"));
        assert_eq!(cookie_value(raw, "other"), Some("val"));
        assert_eq!(cookie_value(raw, "missing"), None);
    }

    #[test]
    fn new_token_is_256_bits_and_unique() {
        let a = new_token();
        let b = new_token();
        assert_ne!(a, b);
        // base64url, no padding, of 32 raw bytes: ceil(32 * 4 / 3) = 43 chars.
        assert_eq!(a.len(), 43);
    }

    #[test]
    fn hash_token_matches_the_store_sha256() {
        assert_eq!(hash_token("x"), crate::store::sha256_hex(b"x"));
    }
}
