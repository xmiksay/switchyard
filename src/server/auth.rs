//! Bearer authentication for `/mcp*` and `/api/v1/*`, and the session-cookie plumbing the
//! browser login builds on. The account gate itself — `disabled_at`, the `member` claim and the
//! permission snapshot's TTL — is [`super::principal::load_principal`], which every path here
//! goes through.
//!
//! A bearer is an OAuth 2.1 access token (`server::oauth`) or a service token. Either failing,
//! [`authenticate_bearer`] returns a [`BearerChallenge`], which callers turn into a `401` with
//! `WWW-Authenticate: Bearer resource_metadata="…"` (RFC 9728). These routes never read the
//! session cookie (design §2: the cookie is for the SPA's `/api/*` only).
//!
//! **A service token carries its owner's snapshot ∩ its own endpoint grants** (identity §2): the
//! owner's current permissions, re-read and re-gated on every use, narrowed by
//! `service_token_endpoints`. A disabled owner's tokens stop working at once and work again
//! after `user enable`. **A space system token** (no owner, roadmap 2d) reaches exactly its space
//! endpoints and nothing else: no account gate, no control plane, no delegation.
//!
//! Tokens and session cookies are 256-bit CSPRNG output, so they are stored as sha256
//! ([`hash_token`]); human passwords get argon2id instead (`store::user`).

use axum::http::{HeaderMap, header};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore;

use crate::config::Config;
use crate::store::{OauthStore, Stores};

pub use crate::authz::EndpointGrants;

use super::identity::{Caller, CallerKind};
use super::principal::{gate_idp, load_principal};
use super::state::AppState;
use crate::credential::Delegation;

pub use super::principal::{create_session, delete_session, resolve_session};

/// Name of the browser session cookie.
pub const SESSION_COOKIE_NAME: &str = "sy_session";

/// A `401` bearer challenge pointing an MCP client at the protected-resource metadata.
pub struct BearerChallenge {
    pub www_authenticate: String,
}

/// A resolved bearer credential: the caller (whose principal carries the endpoint grants) and
/// whether it may reach the control plane (bare `/mcp`).
#[derive(Debug)]
pub struct ResolvedCredential {
    pub caller: Caller,
    /// An OAuth caller always may — a person signed in through a browser. A service token may
    /// only when minted with `control_plane`: a long-lived secret in a config file is the thing
    /// worth narrowing.
    pub control_plane: bool,
}

/// Resolves the bearer of a `/mcp*` or `/api/v1/*` request. Missing, unknown, revoked and
/// expired credentials, and a gated-out owner, all come back as the same challenge.
pub async fn authenticate_bearer(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<ResolvedCredential, BearerChallenge> {
    let Some(token) = bearer_token(headers) else {
        return Err(challenge(&state.cfg));
    };
    let stores = state.stores();

    // An agent's run token (Fáze 7) is looked up first; it never reaches the control plane.
    if token.starts_with(crate::runtime::agent::RUN_TOKEN_PREFIX) {
        return run_token(state, &stores, token).await;
    }

    // A JWT is a raw login-IdP access token — switchyard's own tokens never contain a dot.
    if token.split('.').count() == 3 {
        return idp_token(state, &stores, token).await;
    }

    match OauthStore::new(state.db.clone())
        .resolve_access_token(token)
        .await
    {
        Ok(Some(record)) => return oauth_token(state, &stores, record).await,
        Ok(None) => {}
        Err(e) => {
            tracing::error!(error = %e, "authenticate_bearer: oauth access token lookup failed");
            return Err(challenge(&state.cfg));
        }
    }

    match stores.service_token().resolve(token).await {
        // A space system token (roadmap 2d): no person behind it, so no account gate, no
        // permission snapshot and no delegation — exactly the space endpoints it names.
        Ok(Some(record)) if record.owner_id.is_none() => Ok(ResolvedCredential {
            caller: Caller::new(
                CallerKind::ServiceToken,
                crate::authz::Principal::space_token(record.id, record.endpoints),
            ),
            control_plane: false,
        }),
        Ok(Some(record)) => {
            let Some(owner_id) = record.owner_id else {
                return Err(challenge(&state.cfg));
            };
            let grants = if record.restricted {
                EndpointGrants::Only(record.endpoints.clone())
            } else {
                EndpointGrants::All
            };
            match principal(&stores, &state.cfg, owner_id, grants).await {
                Some(p) => Ok(ResolvedCredential {
                    caller: Caller::new(CallerKind::ServiceToken, p),
                    control_plane: record.control_plane,
                }),
                None => Err(challenge(&state.cfg)),
            }
        }
        Ok(None) => Err(challenge(&state.cfg)),
        Err(e) => {
            // Fail closed: a lookup error is no evidence the token is valid.
            tracing::error!(error = %e, "authenticate_bearer: service token lookup failed");
            Err(challenge(&state.cfg))
        }
    }
}

/// RFC 8707: a token issued for `{base}/mcp/{slug}` reaches only that endpoint; one for
/// `{base}/mcp` (or with no resource) reaches every endpoint the user may call.
pub(crate) fn resource_grants(base_url: &str, resource: Option<&str>) -> EndpointGrants {
    let Some(resource) = resource else {
        return EndpointGrants::All;
    };
    let mcp = format!("{}/mcp", base_url.trim_end_matches('/'));
    let rest = resource.trim_end_matches('/');
    if rest == mcp {
        return EndpointGrants::All;
    }
    match rest
        .strip_prefix(&format!("{mcp}/"))
        .and_then(|slug| slug.parse().ok())
    {
        Some(slug) => EndpointGrants::Only([slug].into()),
        // A resource that is not this server's MCP surface reaches nothing.
        None => EndpointGrants::Only(Default::default()),
    }
}

/// An OAuth access token of switchyard's own AS. A token issued on an MCP grant (2b) refreshes
/// the grant lazily — which re-reads the permission claim — and is refused once the grant is
/// gone (`invalid_grant`, revoke, `user disable`); it then delegates through that grant.
async fn oauth_token(
    state: &AppState,
    stores: &Stores,
    record: crate::store::OauthToken,
) -> Result<ResolvedCredential, BearerChallenge> {
    let mut delegation = Delegation::None;
    if let Some(grant_id) = record.grant_id {
        let ctx = super::grant::GrantCtx::from_state(state);
        match super::grant::ensure_fresh_with(&ctx, grant_id).await {
            Ok(true) => {}
            Ok(false) => return Err(challenge(&state.cfg)),
            Err(e) => {
                tracing::error!(error = %e, "authenticate_bearer: refreshing the MCP grant failed");
                return Err(challenge(&state.cfg));
            }
        }
        delegation = match super::principal::grant_delegation(
            stores,
            grant_id,
            record.user_id,
            crate::credential::GrantKind::Mcp,
        )
        .await
        {
            Ok(d) => d,
            Err(e) => {
                tracing::error!(error = %e, "authenticate_bearer: loading the grant's subject failed");
                return Err(challenge(&state.cfg));
            }
        };
    }
    let grants = resource_grants(&state.cfg.base_url, record.resource.as_deref());
    // RFC 8707: a token issued for `{base}/mcp/{slug}` reaches that endpoint only — the control
    // plane (bare `/mcp`) would let it write definitions and test-run other endpoints.
    let control_plane = matches!(grants, EndpointGrants::All);
    match principal(stores, &state.cfg, record.user_id, grants).await {
        Some(p) => Ok(ResolvedCredential {
            caller: Caller::new(CallerKind::Oauth, p).with_delegation(delegation),
            control_plane,
        }),
        None => Err(challenge(&state.cfg)),
    }
}

/// A raw login-IdP access token (2b, T8): validated against the IdP's JWKS
/// (`credential::jwks`), matched to an existing account by `(iss, sub)` — an unknown subject is
/// refused, there is no sign-up here — and gated on the token's own claim. It delegates as
/// itself and never reaches the control plane.
async fn idp_token(
    state: &AppState,
    stores: &Stores,
    token: &str,
) -> Result<ResolvedCredential, BearerChallenge> {
    let refuse = || Err(challenge(&state.cfg));
    let Some(validator) = &state.idp_tokens else {
        return refuse();
    };
    let claims = match validator.validate(token).await {
        Ok(c) => c,
        Err(e) => {
            tracing::info!(error = %e, "authenticate_bearer: raw IdP token refused");
            return refuse();
        }
    };
    let user = match stores
        .user()
        .get_by_oidc_identity(&claims.issuer, &claims.subject)
        .await
    {
        Ok(Some(user)) => user,
        Ok(None) => return refuse(),
        Err(e) => {
            tracing::error!(error = %e, "authenticate_bearer: user lookup failed");
            return refuse();
        }
    };
    let Some(perms) = gate_idp(&user, &claims.perms, state.cfg.password_login) else {
        return refuse();
    };
    let principal =
        crate::authz::Principal::user(user.id, std::sync::Arc::new(perms), EndpointGrants::All);
    let delegation = Delegation::IdpToken {
        token: crate::secret::Secret::from_raw(token.to_owned()),
        token_hash: crate::runtime::credentials::token_hash(token),
        subject: claims.subject,
        user_id: user.id,
        expires_at: claims.expires_at,
    };
    Ok(ResolvedCredential {
        caller: Caller::new(CallerKind::IdpToken, principal).with_delegation(delegation),
        control_plane: false,
    })
}

/// [`load_principal`], failing closed on a store error.
/// A run token: valid only while its agent run is `dispatched`/`running`. A space agent's is
/// exactly its endpoints (definer rights of the approved agent); a personal agent's is its owner
/// — the account gate on every request — narrowed to the agent's endpoints.
async fn run_token(
    state: &AppState,
    stores: &Stores,
    token: &str,
) -> Result<ResolvedCredential, BearerChallenge> {
    let hash = crate::store::sha256_hex(token.as_bytes());
    let run = match stores.run().resolve_run_token(&hash).await {
        Ok(Some(run)) => run,
        Ok(None) => return Err(challenge(&state.cfg)),
        Err(e) => {
            tracing::error!(error = %e, "authenticate_bearer: run token lookup failed");
            return Err(challenge(&state.cfg));
        }
    };
    let scope = crate::model::Scope::from_owner(run.owner_id);
    let endpoints = match run.agent_slug.parse::<crate::model::Slug>() {
        Ok(slug) => match stores.agent().get(scope, &slug).await {
            Ok(Some(agent)) => agent
                .spec
                .endpoints
                .iter()
                .filter_map(|e| e.parse().ok())
                .collect(),
            _ => return Err(challenge(&state.cfg)),
        },
        Err(_) => return Err(challenge(&state.cfg)),
    };
    let principal = match run.owner_id {
        None => crate::authz::Principal::run_token(run.run_id, endpoints),
        Some(owner) => {
            match principal(stores, &state.cfg, owner, EndpointGrants::Only(endpoints)).await {
                Some(p) => p,
                None => return Err(challenge(&state.cfg)),
            }
        }
    };
    let mut caller = Caller::new(CallerKind::RunToken, principal);
    caller.agent_run = Some(run.run_id);
    Ok(ResolvedCredential {
        caller,
        control_plane: false,
    })
}

async fn principal(
    stores: &Stores,
    cfg: &Config,
    user_id: uuid::Uuid,
    grants: EndpointGrants,
) -> Option<crate::authz::Principal> {
    match load_principal(stores, cfg, user_id, grants).await {
        Ok(p) => p,
        Err(e) => {
            tracing::error!(error = %e, "authenticate_bearer: loading the principal failed");
            None
        }
    }
}

pub(crate) fn challenge(cfg: &Config) -> BearerChallenge {
    BearerChallenge {
        www_authenticate: format!(
            "Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource\"",
            cfg.base_url
        ),
    }
}

/// `Authorization: Bearer <token>`, case-insensitive on the scheme (RFC 6750 clients vary).
fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token)
}

/// Finds `name`'s value in a raw `Cookie` header (`"a=1; b=2"`).
pub fn cookie_value<'a>(cookie_header: &'a str, name: &str) -> Option<&'a str> {
    cookie_header.split(';').find_map(|pair| {
        let (k, v) = pair.trim().split_once('=')?;
        (k == name).then_some(v)
    })
}

/// 256 bits from the OS CSPRNG, base64url without padding — service tokens, session cookies,
/// OIDC `state`/`nonce` and PKCE verifiers.
pub fn new_token() -> String {
    let mut raw = [0u8; 32];
    rand::rng().fill_bytes(&mut raw);
    URL_SAFE_NO_PAD.encode(raw)
}

/// Lowercase hex sha256 of `token`, identical to [`crate::store::sha256_hex`].
pub fn hash_token(token: &str) -> String {
    crate::store::sha256_hex(token.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    use crate::config::Config;

    fn cfg() -> Config {
        Config {
            base_url: "http://h:8080".into(),
            ..Config::for_tests()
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
    fn a_resource_bound_token_reaches_only_its_endpoint() {
        let base = "https://sy.example.com";
        assert_eq!(resource_grants(base, None), EndpointGrants::All);
        assert_eq!(
            resource_grants(base, Some("https://sy.example.com/mcp")),
            EndpointGrants::All
        );
        assert_eq!(
            resource_grants(base, Some("https://sy.example.com/mcp/crm")),
            EndpointGrants::Only(["crm".parse().unwrap()].into())
        );
        assert_eq!(
            resource_grants(base, Some("https://elsewhere.example.com/mcp/crm")),
            EndpointGrants::Only(Default::default())
        );
    }

    #[test]
    fn hash_token_matches_the_store_sha256() {
        assert_eq!(hash_token("x"), crate::store::sha256_hex(b"x"));
    }
}
