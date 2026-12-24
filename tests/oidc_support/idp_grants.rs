//! The mock IdP's 2b half: RS256-signed access tokens and their JWKS, and the token-endpoint
//! grants a delegated or app authorization uses — Entra OBO (`jwt-bearer` +
//! `requested_token_use=on_behalf_of`), RFC 8693 token exchange and client credentials. The
//! downstream tokens are opaque strings naming the flow, subject and scope
//! (`dt|<flow>|<sub>|<scope>|<n>`), which a fixture upstream echoes back so a test can see whose
//! token reached it. Error switches answer `interaction_required` (with a `claims` challenge),
//! `consent_required` or `invalid_grant`.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};

use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde_json::{Value, json};

/// The key every access token is signed with (a throwaway 2048-bit RSA key, test-only).
const KEY_PEM: &str = include_str!("test_rsa.pem");
/// Its public modulus, base64url — the JWKS `n`.
const KEY_N: &str = "joWGNaSDgNI_7CePR4faKkjIvUQG8R_OW1J9mcb_bLg-yHgqhtyHLPti4HsV9si5z2v7tz677J3f4wTu21EhRqCfF7LvNzSDI3y8cV0W6Y_14CnZByB5ZyMy94OiG-hh5dMVBfNG4Mg8TZIfyLrAbVhNTgepq3S1q-1YhM6EUu_elSBS6VQQml5McKwCWfQ3qQ7FOVXEurqMlzUgcNM10ekr_snqPSK-UKIznO4UFmhReknqzOBbqlWw-GdgF5yUPuDWpgd2r1rwdu1j9Z47wvBuUIN1Tt6hjtHKTCCSVN8YKQPonbjjMjAS-M0aUoRnArH2DWb36llU8I8nuHyC2Q";
pub const KID: &str = "test-key-1";

/// Grants and switches the 2b flows need, kept beside the login state in `idp::Inner`.
#[derive(Default)]
pub struct Grants {
    /// Every access token (T0) issued, to check an OBO assertion / subject token against.
    pub issued_access: BTreeSet<String>,
    /// Count per grant type (`obo`, `token_exchange`, `client_credentials`).
    pub calls: BTreeMap<String, u64>,
    /// `Some((error, claims))`: the next delegated exchanges fail with it.
    pub exchange_error: Option<(String, Option<String>)>,
    pub minted: u64,
    /// The `azp` issued access tokens carry (the client presenting them on `/mcp`).
    pub azp: String,
    /// When set, issued access tokens carry this `tid`.
    pub tid: Option<String>,
    /// Sign with this kid instead (`KID` is the one the JWKS lists) — an unknown signing key.
    pub kid_override: Option<String>,
    pub jwks_fetches: u64,
}

pub fn jwks() -> Value {
    json!({"keys": [{"kty": "RSA", "kid": KID, "alg": "RS256", "use": "sig", "n": KEY_N, "e": "AQAB"}]})
}

/// An RS256 access token for `sub` with these `aud`/`azp`/`perms`.
pub fn sign_access(
    issuer: &str,
    g: &Grants,
    sub: &str,
    aud: &str,
    perms: &[String],
    ttl: i64,
) -> String {
    let mut claims = json!({
        "iss": issuer,
        "sub": sub,
        "aud": aud,
        "azp": g.azp,
        "scp": "access",
        "exp": chrono::Utc::now().timestamp() + ttl,
        "nbf": chrono::Utc::now().timestamp() - 5,
        "perms": perms,
    });
    if let Some(tid) = &g.tid {
        claims["tid"] = json!(tid);
    }
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some(g.kid_override.clone().unwrap_or_else(|| KID.to_owned()));
    let key = EncodingKey::from_rsa_pem(KEY_PEM.as_bytes()).expect("test RSA key");
    jsonwebtoken::encode(&header, &claims, &key).expect("signing a test token")
}

/// Signs arbitrary claims (forged-token tests: an ID token, a foreign audience, …).
pub fn sign_claims(claims: &Value) -> String {
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some(KID.to_owned());
    let key = EncodingKey::from_rsa_pem(KEY_PEM.as_bytes()).expect("test RSA key");
    jsonwebtoken::encode(&header, claims, &key).expect("signing test claims")
}

fn subject_of(token: &str) -> Option<String> {
    let payload = token.split('.').nth(1)?;
    let bytes =
        base64::Engine::decode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, payload).ok()?;
    let claims: Value = serde_json::from_slice(&bytes).ok()?;
    claims.get("sub")?.as_str().map(str::to_owned)
}

fn error(code: &str, claims: Option<&str>) -> Response {
    let mut body = json!({ "error": code });
    if let Some(c) = claims {
        body["claims"] = json!(c);
    }
    (StatusCode::BAD_REQUEST, Json(body)).into_response()
}

fn downstream(g: &mut Grants, flow: &str, sub: &str, scope: &str) -> Response {
    g.minted += 1;
    Json(json!({
        "access_token": format!("dt|{flow}|{sub}|{scope}|{}", g.minted),
        "token_type": "Bearer",
        "expires_in": 3600,
    }))
    .into_response()
}

/// The 2b grant types; `None` for one this module does not handle.
pub fn handle(g: &mut Grants, params: &BTreeMap<String, String>) -> Option<Response> {
    let grant_type = params.get("grant_type")?.as_str();
    let scope = params.get("scope").cloned().unwrap_or_default();
    let (flow, assertion) = match grant_type {
        "urn:ietf:params:oauth:grant-type:jwt-bearer" => {
            if params.get("requested_token_use").map(String::as_str) != Some("on_behalf_of") {
                return Some(error("invalid_request", None));
            }
            ("obo", params.get("assertion"))
        }
        "urn:ietf:params:oauth:grant-type:token-exchange" => {
            ("token_exchange", params.get("subject_token"))
        }
        "client_credentials" => {
            *g.calls.entry("client_credentials".into()).or_default() += 1;
            let client = params.get("client_id").cloned().unwrap_or_default();
            return Some(downstream(g, "cc", &format!("app:{client}"), &scope));
        }
        _ => return None,
    };
    *g.calls.entry(flow.into()).or_default() += 1;
    if let Some((code, claims)) = g.exchange_error.clone() {
        return Some(error(&code, claims.as_deref()));
    }
    let Some(assertion) = assertion.filter(|a| g.issued_access.contains(*a)) else {
        return Some(error("invalid_grant", None));
    };
    let sub = subject_of(assertion).unwrap_or_default();
    Some(downstream(g, flow, &sub, &scope))
}
