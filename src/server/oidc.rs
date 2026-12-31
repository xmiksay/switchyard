//! OIDC relying-party client for human login (identity §2). This crate is a *consumer* of the
//! login IdP here — not to be confused with [`super::oauth`], where it is the authorization
//! server for MCP clients.
//!
//! **Permissions come from the ID token** (roadmap R2a/O2), read from the claim named by
//! `SY_OIDC_PERMS_CLAIM`. The token is not signature-checked: OIDC Core §3.1.3.7 permits that when
//! it arrives straight from the token endpoint over TLS, which is the only way this module ever
//! obtains one — `SY_OIDC_ISSUER` and the discovered endpoints must be https (plain http
//! only to a loopback host). Everything else is validated — `iss`, `aud`/`azp`, `exp` and, on
//! login, `nonce`.
//! A refresh response without an `id_token` (OIDC Core §12.2 makes it optional) leaves the
//! snapshot untouched, so `SY_PERMS_TTL_HOURS` keeps running.

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::config::{OidcConfig, is_tls_or_loopback};
use crate::secret::Secret;

/// The scopes every login asks for; `offline_access` is what yields the grant's refresh token.
const BASE_SCOPES: &str = "openid profile email offline_access";

/// The subset of `{issuer}/.well-known/openid-configuration` this client uses.
#[derive(Debug, Clone, Deserialize)]
pub struct Discovery {
    pub authorization_endpoint: String,
    pub token_endpoint: String,
}

pub async fn discover(client: &reqwest::Client, issuer: &str) -> Result<Discovery> {
    let url = format!("{issuer}/.well-known/openid-configuration");
    let discovery = client
        .get(&url)
        .send()
        .await
        .with_context(|| format!("fetching {url}"))?
        .error_for_status()
        .with_context(|| format!("{url} returned an error status"))?
        .json::<Discovery>()
        .await
        .with_context(|| format!("parsing {url} as OIDC discovery metadata"))?;
    discovery.ensure_tls()?;
    Ok(discovery)
}

impl Discovery {
    /// The unsigned ID token is only trustworthy over TLS (see the module doc), so a discovery
    /// document pointing the token exchange at plain http is refused, loopback excepted.
    pub fn ensure_tls(&self) -> Result<()> {
        for (name, value) in [
            ("authorization_endpoint", &self.authorization_endpoint),
            ("token_endpoint", &self.token_endpoint),
        ] {
            if !is_tls_or_loopback(value) {
                bail!("provider's {name} must be https (or loopback http), got {value:?}");
            }
        }
        Ok(())
    }
}

/// A PKCE verifier/challenge pair (RFC 7636, `S256`): the verifier is the round's secret.
pub struct Pkce {
    pub verifier: Secret,
    pub challenge: String,
}

pub fn generate_pkce() -> Pkce {
    let verifier = super::auth::new_token();
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    Pkce {
        verifier: Secret::from_raw(verifier),
        challenge,
    }
}

pub fn scopes(cfg: &OidcConfig) -> String {
    std::iter::once(BASE_SCOPES)
        .chain(cfg.extra_scopes.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn authorize_url(
    discovery: &Discovery,
    cfg: &OidcConfig,
    state: &str,
    code_challenge: &str,
    nonce: &str,
    prompt: Option<&str>,
    login_hint: Option<&str>,
) -> Result<url::Url> {
    let mut url = url::Url::parse(&discovery.authorization_endpoint)
        .context("provider's authorization_endpoint is not a valid URL")?;
    {
        let mut pairs = url.query_pairs_mut();
        if let Some(p) = prompt {
            pairs.append_pair("prompt", p);
        }
        if let Some(h) = login_hint {
            pairs.append_pair("login_hint", h);
        }
    }
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &cfg.client_id)
        .append_pair("redirect_uri", &cfg.redirect_uri)
        .append_pair("scope", &scopes(cfg))
        .append_pair("state", state)
        .append_pair("nonce", nonce)
        .append_pair("code_challenge", code_challenge)
        .append_pair("code_challenge_method", "S256");
    Ok(url)
}

#[derive(Deserialize)]
struct TokenResponse {
    #[serde(default)]
    access_token: Option<String>,
    #[serde(default)]
    id_token: Option<String>,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: Option<u64>,
}

/// What a token-endpoint response yields. The access token is the caller's identity/T0 (`aud` =
/// switchyard when `SY_OIDC_EXTRA_SCOPES` asks for switchyard's scope): the assertion a delegated
/// authorization exchanges (OBO / token exchange). It stays a [`Secret`].
pub struct Tokens {
    pub access_token: Option<Secret>,
    pub id_token: Option<String>,
    pub refresh_token: Option<Secret>,
    pub expires_in: Option<u64>,
}

impl From<TokenResponse> for Tokens {
    fn from(r: TokenResponse) -> Self {
        Tokens {
            access_token: r.access_token.map(Secret::from_raw),
            id_token: r.id_token,
            refresh_token: r.refresh_token.map(Secret::from_raw),
            expires_in: r.expires_in,
        }
    }
}

/// A refresh either fails for good (`invalid_grant`: revoked, expired, Conditional Access —
/// the grant must go) or transiently (network, 5xx, anything else — keep the grant and let
/// the snapshot's TTL decide).
#[derive(Debug, thiserror::Error)]
pub enum RefreshError {
    #[error("the IdP rejected the refresh token (invalid_grant)")]
    InvalidGrant,
    #[error("{0:#}")]
    Transient(anyhow::Error),
}

/// Authorization-code exchange (RFC 6749 §4.1.3), `client_secret_basic`.
pub async fn exchange_code(
    client: &reqwest::Client,
    discovery: &Discovery,
    cfg: &OidcConfig,
    code: &Secret,
    code_verifier: &Secret,
) -> Result<Tokens> {
    let params = [
        ("grant_type", "authorization_code"),
        ("code", code.expose_for_token_request()),
        ("redirect_uri", cfg.redirect_uri.as_str()),
        ("code_verifier", code_verifier.expose_for_token_request()),
        ("client_id", cfg.client_id.as_str()),
    ];
    let response = token_request(client, discovery, cfg, &params).await?;
    let response = response
        .error_for_status()
        .context("token endpoint returned an error status")?;
    let body: TokenResponse = response
        .json()
        .await
        .context("parsing the token endpoint's response")?;
    Ok(body.into())
}

/// Refresh-token grant (RFC 6749 §6).
pub async fn refresh(
    client: &reqwest::Client,
    discovery: &Discovery,
    cfg: &OidcConfig,
    refresh_token: &Secret,
) -> Result<Tokens, RefreshError> {
    let scope = scopes(cfg);
    let params = [
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token.expose_for_token_request()),
        ("client_id", cfg.client_id.as_str()),
        ("scope", scope.as_str()),
    ];
    let response = token_request(client, discovery, cfg, &params)
        .await
        .map_err(RefreshError::Transient)?;
    let status = response.status();
    if status == reqwest::StatusCode::BAD_REQUEST || status == reqwest::StatusCode::UNAUTHORIZED {
        let body: Value = response.json().await.unwrap_or(Value::Null);
        if body.get("error").and_then(Value::as_str) == Some("invalid_grant") {
            return Err(RefreshError::InvalidGrant);
        }
        return Err(RefreshError::Transient(anyhow!(
            "refresh rejected with {status}"
        )));
    }
    if !status.is_success() {
        return Err(RefreshError::Transient(anyhow!(
            "refresh failed with {status}"
        )));
    }
    let body: TokenResponse = response
        .json()
        .await
        .map_err(|e| RefreshError::Transient(anyhow!(e).context("parsing refresh response")))?;
    Ok(body.into())
}

async fn token_request(
    client: &reqwest::Client,
    discovery: &Discovery,
    cfg: &OidcConfig,
    params: &[(&str, &str)],
) -> Result<reqwest::Response> {
    let auth_header = cfg
        .client_secret
        .clone()
        .into_basic_auth_header(&cfg.client_id)
        .context("building the token request's Basic auth header")?;
    client
        .post(&discovery.token_endpoint)
        .header(reqwest::header::AUTHORIZATION, auth_header)
        .form(params)
        .send()
        .await
        .context("sending the token request")
}

/// The validated ID token claims switchyard uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdClaims {
    pub subject: String,
    pub email: Option<String>,
    pub name: Option<String>,
    pub perms: Vec<String>,
}

/// Decodes an ID token's payload and validates `iss`, `aud`/`azp`, `exp` and — when given —
/// `nonce`. See the module doc for why there is no signature check.
pub fn decode_id_token(raw: &str, cfg: &OidcConfig, nonce: Option<&str>) -> Result<IdClaims> {
    let mut parts = raw.split('.');
    let (Some(_header), Some(payload), Some(_sig), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        bail!("id_token is not a compact JWS");
    };
    let bytes = URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .context("id_token payload is not base64url")?;
    let claims: Value = serde_json::from_slice(&bytes).context("id_token payload is not JSON")?;
    let str_claim = |name: &str| claims.get(name).and_then(Value::as_str);

    if str_claim("iss").map(|i| i.trim_end_matches('/')) != Some(cfg.issuer.as_str()) {
        bail!("id_token iss does not match the configured issuer");
    }
    let audiences: Vec<&str> = match claims.get("aud") {
        Some(Value::String(a)) => vec![a.as_str()],
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    if !audiences.contains(&cfg.client_id.as_str()) {
        bail!("id_token aud does not contain this client");
    }
    // OIDC Core §3.1.3.7 steps 4-5: several audiences make `azp` mandatory, and whenever `azp`
    // is present it must name this client.
    let azp = str_claim("azp");
    if audiences.len() > 1 && azp.is_none() {
        bail!("id_token has several audiences but no azp");
    }
    if azp.is_some_and(|a| a != cfg.client_id) {
        bail!("id_token azp is not this client");
    }
    let exp = claims
        .get("exp")
        .and_then(Value::as_i64)
        .ok_or_else(|| anyhow!("id_token has no exp"))?;
    if exp <= chrono::Utc::now().timestamp() {
        bail!("id_token has expired");
    }
    if let Some(expected) = nonce
        && str_claim("nonce") != Some(expected)
    {
        bail!("id_token nonce does not match the login flow");
    }
    let subject = str_claim("sub")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("id_token has no sub"))?
        .to_owned();
    let perms = match claims.get(&cfg.perms_claim) {
        Some(Value::Array(values)) => values
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        Some(Value::String(one)) => vec![one.clone()],
        _ => Vec::new(),
    };
    Ok(IdClaims {
        subject,
        email: str_claim("email").map(str::to_owned),
        name: str_claim("name").map(str::to_owned),
        perms,
    })
}

#[cfg(test)]
#[path = "oidc_tests.rs"]
mod tests;
