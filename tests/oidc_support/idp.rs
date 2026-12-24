//! A minimal, real OIDC provider for the login tests — a genuine `axum::serve` listener, since
//! `server::oidc` reaches it over `reqwest`. It implements discovery and a token endpoint with
//! both grants switchyard uses:
//!
//! - `authorization_code`: recomputes the PKCE `S256` challenge from the verifier and rejects a
//!   mismatch, then issues an ID token carrying the login's `nonce`.
//! - `refresh_token`: rotates the refresh token and detects reuse (an old token is
//!   `invalid_grant`), like a real IdP with rotation. Can be switched to always answer
//!   `invalid_grant`, to omit the ID token, or to stall (to exercise concurrent refreshes).
//!
//! It also serves `/jwks` and `/authorize` and the 2b grants (`idp_grants`): every access token
//! it issues is an RS256 JWT (`aud` = switchyard's client id) usable as an OBO assertion.
//!
//! The permission claim (`perms`) is settable at any time, which is how the tests change a
//! user's roles "in the IdP" between login and refresh. ID tokens are unsigned (`alg: none`
//! shape) — switchyard does not verify signatures on tokens it got straight from the token
//! endpoint over TLS (OIDC Core §3.1.3.7).
#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Json, Redirect, Response};
use axum::routing::{get, post};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::idp_grants::{self, Grants};

pub const CLIENT_ID: &str = "test-client";

#[derive(Default)]
struct Inner {
    expected_code_challenge: Option<String>,
    nonce: Option<String>,
    sub: String,
    email: String,
    perms: Vec<String>,
    /// The one refresh token currently valid; every refresh rotates it.
    current_refresh: Option<String>,
    issued: u64,
    invalid_grant: bool,
    omit_id_token_on_refresh: bool,
    omit_perms_claim: bool,
    refresh_delay: Option<Duration>,
    expires_in: u64,
    token_calls: u64,
    refresh_calls: u64,
    seen_token_auth_headers: Vec<String>,
    grants: Grants,
    /// `/authorize` with `prompt=none` answers `login_required` (no session at the IdP).
    login_required_on_prompt_none: bool,
    /// Every `/authorize` query, in order.
    authorize_queries: Vec<HashMap<String, String>>,
}

#[derive(Clone)]
pub struct MockIdp {
    pub base_url: String,
    inner: Arc<Mutex<Inner>>,
}

type St = State<(String, Arc<Mutex<Inner>>)>;

impl MockIdp {
    pub async fn start() -> Self {
        let inner = Arc::new(Mutex::new(Inner {
            expires_in: 300,
            ..Inner::default()
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("binding an ephemeral loopback port");
        let addr: SocketAddr = listener.local_addr().expect("listener has a local address");
        let base_url = format!("http://{addr}");
        let app = Router::new()
            .route("/.well-known/openid-configuration", get(discovery))
            .route("/token", post(token))
            .route("/jwks", get(jwks))
            .route("/authorize", get(authorize))
            .with_state((base_url.clone(), Arc::clone(&inner)));
        tokio::spawn(async move {
            axum::serve(listener, app).await.expect("mock idp run loop");
        });
        Self { base_url, inner }
    }

    fn with<R>(&self, f: impl FnOnce(&mut Inner) -> R) -> R {
        f(&mut self.inner.lock().expect("idp lock"))
    }

    /// What the next code exchange must match: read both off the authorize redirect.
    pub fn expect_login(&self, code_challenge: &str, nonce: &str) {
        self.with(|i| {
            i.expected_code_challenge = Some(code_challenge.to_owned());
            i.nonce = Some(nonce.to_owned());
        });
    }

    pub fn set_identity(&self, sub: &str, email: &str, perms: &[&str]) {
        self.with(|i| {
            i.sub = sub.to_owned();
            i.email = email.to_owned();
            i.perms = perms.iter().map(|p| p.to_string()).collect();
        });
    }

    pub fn set_perms(&self, perms: &[&str]) {
        self.with(|i| i.perms = perms.iter().map(|p| p.to_string()).collect());
    }

    pub fn set_invalid_grant(&self, on: bool) {
        self.with(|i| i.invalid_grant = on);
    }

    pub fn set_omit_id_token_on_refresh(&self, on: bool) {
        self.with(|i| i.omit_id_token_on_refresh = on);
    }

    pub fn set_omit_perms_claim(&self, on: bool) {
        self.with(|i| i.omit_perms_claim = on);
    }

    pub fn set_refresh_delay(&self, delay: Option<Duration>) {
        self.with(|i| i.refresh_delay = delay);
    }

    pub fn current_refresh_token(&self) -> Option<String> {
        self.with(|i| i.current_refresh.clone())
    }

    pub fn token_calls(&self) -> u64 {
        self.with(|i| i.token_calls)
    }

    pub fn refresh_calls(&self) -> u64 {
        self.with(|i| i.refresh_calls)
    }

    pub fn seen_token_auth_headers(&self) -> Vec<String> {
        self.with(|i| i.seen_token_auth_headers.clone())
    }

    /// The next delegated exchanges (OBO / token exchange) fail with `error` (and `claims`).
    pub fn set_exchange_error(&self, error: Option<(&str, Option<&str>)>) {
        self.with(|i| {
            i.grants.exchange_error = error.map(|(e, c)| (e.to_owned(), c.map(str::to_owned)))
        });
    }

    /// How many token requests of this grant (`obo`, `token_exchange`, `client_credentials`).
    pub fn grant_calls(&self, flow: &str) -> u64 {
        self.with(|i| i.grants.calls.get(flow).copied().unwrap_or(0))
    }

    pub fn set_azp(&self, azp: &str) {
        self.with(|i| i.grants.azp = azp.to_owned());
    }

    pub fn set_tid(&self, tid: Option<&str>) {
        self.with(|i| i.grants.tid = tid.map(str::to_owned));
    }

    pub fn set_kid_override(&self, kid: Option<&str>) {
        self.with(|i| i.grants.kid_override = kid.map(str::to_owned));
    }

    pub fn jwks_fetches(&self) -> u64 {
        self.with(|i| i.grants.jwks_fetches)
    }

    /// A signed access token for the current identity, as an MCP client would get from this
    /// IdP for switchyard (`aud` = `aud`); registered as a valid OBO assertion too.
    pub fn access_token_for(&self, aud: &str) -> String {
        let base = self.base_url.clone();
        self.with(|i| {
            let t = idp_grants::sign_access(&base, &i.grants, &i.sub, aud, &i.perms, 300);
            i.grants.issued_access.insert(t.clone());
            t
        })
    }

    pub fn set_login_required_on_prompt_none(&self, on: bool) {
        self.with(|i| i.login_required_on_prompt_none = on);
    }

    pub fn authorize_queries(&self) -> Vec<HashMap<String, String>> {
        self.with(|i| i.authorize_queries.clone())
    }
}

async fn jwks(State((_, inner)): St) -> Json<Value> {
    inner.lock().expect("idp lock").grants.jwks_fetches += 1;
    Json(idp_grants::jwks())
}

/// The IdP's own sign-in, collapsed: with a "session" it redirects straight back with a code
/// (recording the PKCE challenge and nonce the exchange must then match); `prompt=none` without
/// one answers `login_required`.
async fn authorize(State((_, inner)): St, Query(q): Query<HashMap<String, String>>) -> Response {
    let mut i = inner.lock().expect("idp lock");
    i.authorize_queries.push(q.clone());
    let redirect = q.get("redirect_uri").cloned().unwrap_or_default();
    let state = q.get("state").cloned().unwrap_or_default();
    if q.get("prompt").map(String::as_str) == Some("none") && i.login_required_on_prompt_none {
        return Redirect::to(&format!("{redirect}?error=login_required&state={state}"))
            .into_response();
    }
    i.expected_code_challenge = q.get("code_challenge").cloned();
    i.nonce = q.get("nonce").cloned();
    Redirect::to(&format!("{redirect}?code=idp-code&state={state}")).into_response()
}

async fn discovery(State((base_url, _)): St) -> Json<Value> {
    Json(json!({
        "issuer": base_url,
        "authorization_endpoint": format!("{base_url}/authorize"),
        "token_endpoint": format!("{base_url}/token"),
        "jwks_uri": format!("{base_url}/jwks"),
    }))
}

fn error(code: &str) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({ "error": code }))).into_response()
}

fn id_token(base_url: &str, i: &Inner, nonce: Option<&str>) -> String {
    let mut claims = json!({
        "iss": base_url,
        "aud": CLIENT_ID,
        "sub": i.sub,
        "email": i.email,
        "exp": chrono::Utc::now().timestamp() + 300,
        "perms": i.perms,
    });
    if let Some(n) = nonce {
        claims["nonce"] = json!(n);
    }
    if i.omit_perms_claim
        && let Some(map) = claims.as_object_mut()
    {
        map.remove("perms");
    }
    format!(
        "{}.{}.",
        URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    )
}

/// T0: the user's access token with `aud` = switchyard — what a delegated exchange presents.
fn issue_t0(base_url: &str, i: &mut Inner) -> String {
    let t = idp_grants::sign_access(base_url, &i.grants, &i.sub, CLIENT_ID, &i.perms, 300);
    i.grants.issued_access.insert(t.clone());
    t
}

fn rotate(i: &mut Inner) -> String {
    i.issued += 1;
    let rt = format!("rt-{}", i.issued);
    i.current_refresh = Some(rt.clone());
    rt
}

async fn token(
    State((base_url, inner)): St,
    headers: HeaderMap,
    Form(params): Form<HashMap<String, String>>,
) -> Response {
    let auth_header = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let delay = {
        let mut i = inner.lock().expect("idp lock");
        i.token_calls += 1;
        i.seen_token_auth_headers.push(auth_header);
        (params.get("grant_type").map(String::as_str) == Some("refresh_token"))
            .then_some(i.refresh_delay)
            .flatten()
    };
    if let Some(d) = delay {
        tokio::time::sleep(d).await;
    }
    let mut i = inner.lock().expect("idp lock");
    let ordered: BTreeMap<String, String> = params.clone().into_iter().collect();
    if let Some(response) = idp_grants::handle(&mut i.grants, &ordered) {
        return response;
    }
    match params.get("grant_type").map(String::as_str) {
        Some("authorization_code") => {
            let Some(verifier) = params.get("code_verifier") else {
                return error("invalid_request");
            };
            let computed = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
            if Some(&computed) != i.expected_code_challenge.as_ref() {
                return error("invalid_grant");
            }
            let nonce = i.nonce.clone();
            let refresh = rotate(&mut i);
            let access = issue_t0(&base_url, &mut i);
            Json(json!({
                "access_token": access,
                "token_type": "Bearer",
                "expires_in": i.expires_in,
                "refresh_token": refresh,
                "id_token": id_token(&base_url, &i, nonce.as_deref()),
            }))
            .into_response()
        }
        Some("refresh_token") => {
            i.refresh_calls += 1;
            let presented = params.get("refresh_token").cloned();
            if i.invalid_grant || presented.is_none() || presented != i.current_refresh {
                return error("invalid_grant");
            }
            let refresh = rotate(&mut i);
            let access = issue_t0(&base_url, &mut i);
            let mut body = json!({
                "access_token": access,
                "token_type": "Bearer",
                "expires_in": i.expires_in,
                "refresh_token": refresh,
            });
            if !i.omit_id_token_on_refresh {
                body["id_token"] = json!(id_token(&base_url, &i, None));
            }
            Json(body).into_response()
        }
        _ => error("unsupported_grant_type"),
    }
}
