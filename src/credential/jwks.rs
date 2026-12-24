//! Raw login-IdP access tokens on `/mcp` (identity §2, roadmap §4; 2a O4 deferred here):
//! [`AccessTokenValidator`] is the seam, [`JwksValidator`] the implementation.
//!
//! Only an **access token** of the login IdP is accepted, never an ID token: signed RS256 /
//! ES256 / PS256 with a key from the issuer's JWKS (`none` and HS* are refused), `iss` = the
//! configured issuer, `aud` ∈ `SY_OIDC_AUDIENCES`, `exp`/`nbf` with 60 s leeway, `azp` (or Entra
//! `appid`) ∈ `SY_OIDC_ALLOWED_CLIENTS`, optionally `tid` = `SY_OIDC_TENANT_ID`, and it must look
//! like an access token (`typ: at+jwt`, a `scp`/`scope` claim, or Keycloak's `typ: Bearer`) and
//! carry no `nonce`. Permissions come from the token's own claim, per request.
//!
//! An unknown `kid` refetches the JWKS — at most once a minute, so a stream of forged tokens
//! cannot turn into a stream of requests to the IdP.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::{DateTime, TimeZone, Utc};
use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde_json::Value;
use tokio::sync::Mutex;

/// What a raw access token must satisfy.
#[derive(Debug, Clone)]
pub struct AccessTokenPolicy {
    pub issuer: String,
    pub audiences: BTreeSet<String>,
    pub allowed_clients: BTreeSet<String>,
    pub tenant: Option<String>,
    pub perms_claim: String,
}

/// The validated claims switchyard uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdpAccessClaims {
    pub issuer: String,
    pub subject: String,
    pub client: String,
    pub perms: Vec<String>,
    pub expires_at: DateTime<Utc>,
}

/// Why a token was refused. Deliberately coarse: the reason is logged, the caller only sees 401.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("access token rejected: {0}")]
pub struct TokenRejected(pub String);

fn reject(why: impl Into<String>) -> TokenRejected {
    TokenRejected(why.into())
}

/// The IdP-token validation seam.
#[async_trait]
pub trait AccessTokenValidator: Send + Sync {
    async fn validate(&self, raw: &str) -> Result<IdpAccessClaims, TokenRejected>;
}

const REFETCH_EVERY: Duration = Duration::from_secs(60);
const LEEWAY_SECS: u64 = 60;

struct Keys {
    set: JwkSet,
    fetched_at: Option<Instant>,
}

pub struct JwksValidator {
    http: reqwest::Client,
    policy: AccessTokenPolicy,
    keys: Mutex<Keys>,
}

impl JwksValidator {
    pub fn new(http: reqwest::Client, policy: AccessTokenPolicy) -> Self {
        Self {
            http,
            policy,
            keys: Mutex::new(Keys {
                set: JwkSet { keys: Vec::new() },
                fetched_at: None,
            }),
        }
    }

    async fn fetch(&self) -> Result<JwkSet, TokenRejected> {
        #[derive(serde::Deserialize)]
        struct Discovery {
            jwks_uri: String,
        }
        let url = format!(
            "{}/.well-known/openid-configuration",
            self.policy.issuer.trim_end_matches('/')
        );
        let discovery: Discovery = self
            .http
            .get(&url)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|e| reject(format!("discovery: {}", e.without_url())))?
            .json()
            .await
            .map_err(|_| reject("discovery has no jwks_uri"))?;
        self.http
            .get(&discovery.jwks_uri)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|e| reject(format!("jwks: {}", e.without_url())))?
            .json()
            .await
            .map_err(|_| reject("jwks is malformed"))
    }

    /// The key for `kid`, refetching the JWKS when it is unknown (rate-limited).
    async fn key(&self, kid: Option<&str>) -> Result<DecodingKey, TokenRejected> {
        let mut keys = self.keys.lock().await;
        let find = |set: &JwkSet| match kid {
            Some(kid) => set.find(kid).cloned(),
            None if set.keys.len() == 1 => set.keys.first().cloned(),
            None => None,
        };
        let jwk = match find(&keys.set) {
            Some(jwk) => jwk,
            None => {
                let stale = keys
                    .fetched_at
                    .is_none_or(|at| at.elapsed() >= REFETCH_EVERY);
                if !stale {
                    return Err(reject("unknown signing key"));
                }
                keys.set = self.fetch().await?;
                keys.fetched_at = Some(Instant::now());
                find(&keys.set).ok_or_else(|| reject("unknown signing key"))?
            }
        };
        DecodingKey::from_jwk(&jwk).map_err(|_| reject("unusable signing key"))
    }
}

#[async_trait]
impl AccessTokenValidator for JwksValidator {
    async fn validate(&self, raw: &str) -> Result<IdpAccessClaims, TokenRejected> {
        let header = decode_header(raw).map_err(|_| reject("not a JWT"))?;
        if !matches!(
            header.alg,
            Algorithm::RS256 | Algorithm::ES256 | Algorithm::PS256
        ) {
            return Err(reject("signing algorithm not allowed"));
        }
        let key = self.key(header.kid.as_deref()).await?;
        let mut validation = Validation::new(header.alg);
        validation.leeway = LEEWAY_SECS;
        validation.validate_nbf = true;
        validation.set_issuer(&[
            self.policy.issuer.as_str(),
            &format!("{}/", self.policy.issuer.trim_end_matches('/')),
        ]);
        let audiences: Vec<&str> = self.policy.audiences.iter().map(String::as_str).collect();
        validation.set_audience(&audiences);
        validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
        let claims = decode::<Value>(raw, &key, &validation)
            .map_err(|e| reject(format!("{:?}", e.kind())))?
            .claims;
        check_claims(&self.policy, header.typ.as_deref(), &claims)
    }
}

/// Everything past the signature, `iss`, `aud` and the timestamps. Pure, so unit-tested.
pub fn check_claims(
    policy: &AccessTokenPolicy,
    header_typ: Option<&str>,
    claims: &Value,
) -> Result<IdpAccessClaims, TokenRejected> {
    let str_claim = |name: &str| claims.get(name).and_then(Value::as_str);
    if claims.get("nonce").is_some() {
        return Err(reject("an ID token is not an access token"));
    }
    let looks_like_access = header_typ.is_some_and(|t| t.eq_ignore_ascii_case("at+jwt"))
        || claims.get("scp").is_some()
        || claims.get("scope").is_some()
        || str_claim("typ") == Some("Bearer");
    if !looks_like_access {
        return Err(reject("not an access token"));
    }
    let client = str_claim("azp")
        .or_else(|| str_claim("appid"))
        .ok_or_else(|| reject("no azp/appid"))?;
    if !policy.allowed_clients.contains(client) {
        return Err(reject("client not allowed"));
    }
    if let Some(tenant) = &policy.tenant
        && str_claim("tid") != Some(tenant.as_str())
    {
        return Err(reject("foreign tenant"));
    }
    let subject = str_claim("sub")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| reject("no sub"))?;
    let exp = claims
        .get("exp")
        .and_then(Value::as_i64)
        .ok_or_else(|| reject("no exp"))?;
    let perms = match claims.get(&policy.perms_claim) {
        Some(Value::Array(values)) => values
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        Some(Value::String(one)) => vec![one.clone()],
        _ => Vec::new(),
    };
    Ok(IdpAccessClaims {
        issuer: policy.issuer.clone(),
        subject: subject.to_owned(),
        client: client.to_owned(),
        perms,
        expires_at: Utc
            .timestamp_opt(exp, 0)
            .single()
            .ok_or_else(|| reject("bad exp"))?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn policy() -> AccessTokenPolicy {
        AccessTokenPolicy {
            issuer: "https://idp.example.com".into(),
            audiences: BTreeSet::from(["api://switchyard".into()]),
            allowed_clients: BTreeSet::from(["claude".into()]),
            tenant: Some("t1".into()),
            perms_claim: "roles".into(),
        }
    }

    fn token() -> Value {
        json!({"sub": "u1", "azp": "claude", "tid": "t1", "scp": "mcp", "exp": 4_000_000_000i64,
               "roles": ["member"]})
    }

    #[test]
    fn a_good_access_token_passes() {
        let c = check_claims(&policy(), None, &token()).unwrap();
        assert_eq!(c.subject, "u1");
        assert_eq!(c.perms, vec!["member".to_owned()]);
    }

    #[test]
    fn refuses_id_tokens_foreign_clients_and_tenants() {
        let p = policy();
        let mut t = token();
        t["nonce"] = json!("n");
        assert!(check_claims(&p, None, &t).is_err(), "ID token");
        let mut t = token();
        t["azp"] = json!("other");
        assert!(check_claims(&p, None, &t).is_err(), "foreign azp");
        let mut t = token();
        t["tid"] = json!("t2");
        assert!(check_claims(&p, None, &t).is_err(), "foreign tid");
        let mut t = token();
        t.as_object_mut().unwrap().remove("scp");
        assert!(
            check_claims(&p, None, &t).is_err(),
            "no access-token marker"
        );
        assert!(
            check_claims(&p, Some("at+jwt"), &t).is_ok(),
            "typ at+jwt is a marker"
        );
        let mut t = token();
        t.as_object_mut().unwrap().remove("azp");
        t["appid"] = json!("claude");
        assert!(check_claims(&p, None, &t).is_ok(), "Entra appid");
    }
}
