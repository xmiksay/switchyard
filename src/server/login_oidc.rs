//! `GET /login/oidc/start` and `GET /login/oidc/callback` — the production login (identity §2).
//! [`super::oidc`] talks to the provider; this module owns the flow cookie and turns a successful
//! callback into a permission snapshot, a session grant and the session cookie.
//!
//! **The flow cookie (`sy_oidc_flow`) is the CSRF/PKCE/replay anchor.** `start` picks a random
//! `state`, `nonce` and PKCE verifier, sends the provider only their public halves, and keeps
//! them in an `HttpOnly` cookie scoped to `/login/oidc`. `callback` requires the returned `state`
//! to match, and the ID token's `nonce` to match. The cookie is single-use: every path out of
//! `callback` clears it.
//!
//! **The gate runs before a user row exists:** a disabled account or a claim without `member` is
//! refused and nothing is written (design §3).
//!
//! On any failure the callback redirects to the same generic `/login?error=oidc`; the reason is
//! only logged — provider text never reaches a page this crate serves.

use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Redirect, Response};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::authz::{Perms, Role};
use crate::config::{Config, OidcConfig};
use crate::secret::Secret;
use crate::store::{NewGrant, OidcLogin};

use super::login::{set_cookie_header, validate_next};
use super::state::AppState;
use super::{auth, oidc};

const OIDC_FLOW_COOKIE_NAME: &str = "sy_oidc_flow";
pub(super) const FLOW_TTL_SECS: u64 = 600;
/// When the IdP does not say how long the access token lives.
const DEFAULT_EXPIRES_IN_SECS: i64 = 300;

#[derive(Debug, Clone, Deserialize)]
pub struct OidcCallbackQuery {
    /// The IdP's authorization code: a credential until it is exchanged, so a [`Secret`].
    #[serde(default)]
    pub code: Option<Secret>,
    #[serde(default)]
    pub state: Option<String>,
    /// Present when the provider itself denied or errored the request (RFC 6749 §4.1.2.1) —
    /// its value is never shown to the browser, only logged.
    #[serde(default)]
    pub error: Option<String>,
}

/// No `Debug`: `verifier` is the PKCE secret of the round (#61), a [`Secret`] written into the
/// flow cookie by its one serializing exit.
#[derive(Serialize, Deserialize)]
pub(super) struct FlowState {
    pub(super) state: String,
    #[serde(serialize_with = "Secret::serialize_into_flow_cookie")]
    pub(super) verifier: Secret,
    pub(super) nonce: String,
    pub(super) next: String,
    /// Set when this round obtains an MCP grant at OAuth consent (2b) rather than a login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) mcp_grant: Option<super::mcp_grant::McpGrantRound>,
}

/// `GET /login/oidc/start` — discovers the provider, mints `state`/`nonce`/PKCE, stashes them
/// in the flow cookie, and redirects to the provider's authorization endpoint.
pub async fn get_oidc_start(
    state: &AppState,
    oidc_cfg: &OidcConfig,
    next: Option<&str>,
) -> Response {
    let next = validate_next(next).unwrap_or("/").to_owned();
    let discovery = match oidc::discover(&state.http, &oidc_cfg.issuer).await {
        Ok(d) => d,
        Err(e) => {
            tracing::error!(error = %e, "oidc start: discovery failed");
            return login_failed_redirect(&next);
        }
    };
    let pkce = oidc::generate_pkce();
    let flow = FlowState {
        state: auth::new_token(),
        verifier: pkce.verifier,
        nonce: auth::new_token(),
        next,
        mcp_grant: None,
    };
    let authorize_url = match oidc::authorize_url(
        &discovery,
        oidc_cfg,
        &flow.state,
        &pkce.challenge,
        &flow.nonce,
        None,
        None,
    ) {
        Ok(u) => u,
        Err(e) => {
            tracing::error!(error = %e, "oidc start: building the authorize url failed");
            return login_failed_redirect(&flow.next);
        }
    };
    let mut response = Redirect::to(authorize_url.as_str()).into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        flow_cookie_header(&state.cfg, &encode_flow(&flow), FLOW_TTL_SECS),
    );
    response
}

/// `GET /login/oidc/callback` — verifies `state`, exchanges the code (PKCE), validates the ID
/// token (`nonce` included), applies the account gate *before* any user row is written, then
/// stores the permission snapshot, the session grant and the session.
pub async fn get_oidc_callback(
    state: &AppState,
    oidc_cfg: &OidcConfig,
    query: OidcCallbackQuery,
    cookie_header: Option<&str>,
) -> Response {
    let cfg = &state.cfg;
    let Some(flow) = cookie_header
        .and_then(|h| auth::cookie_value(h, OIDC_FLOW_COOKIE_NAME))
        .and_then(decode_flow)
    else {
        tracing::warn!("oidc callback: missing or unreadable flow cookie");
        return clear_flow_and_fail(cfg, "/");
    };
    if let Some(round) = flow.mcp_grant.clone() {
        return super::mcp_grant::callback(state, oidc_cfg, query, &flow, round, cookie_header)
            .await;
    }
    if let Some(err) = query.error {
        tracing::warn!(provider_error = %err, "oidc callback: provider returned an error");
        return clear_flow_and_fail(cfg, &flow.next);
    }
    let (Some(code), Some(returned_state)) = (query.code, query.state) else {
        tracing::warn!("oidc callback: missing code or state");
        return clear_flow_and_fail(cfg, &flow.next);
    };
    // A single-use, server-issued token bound to this cookie — a plain comparison is enough.
    if returned_state != flow.state {
        tracing::warn!("oidc callback: state parameter did not match the flow cookie");
        return clear_flow_and_fail(cfg, &flow.next);
    }
    match complete_login(state, oidc_cfg, &code, &flow).await {
        Ok(cookie_value) => {
            let mut response = Redirect::to(&flow.next).into_response();
            let headers = response.headers_mut();
            headers.append(
                header::SET_COOKIE,
                set_cookie_header(cfg, &cookie_value, cfg.session_ttl.as_secs()),
            );
            headers.append(header::SET_COOKIE, clear_flow_cookie(cfg));
            response
        }
        Err(e) => {
            tracing::warn!(error = %e, "oidc callback: login refused");
            clear_flow_and_fail(cfg, &flow.next)
        }
    }
}

/// Everything after `state` checks out; returns the new session's cookie value.
async fn complete_login(
    state: &AppState,
    oidc_cfg: &OidcConfig,
    code: &Secret,
    flow: &FlowState,
) -> anyhow::Result<String> {
    use anyhow::{Context, bail};

    let discovery = oidc::discover(&state.http, &oidc_cfg.issuer).await?;
    let tokens =
        oidc::exchange_code(&state.http, &discovery, oidc_cfg, code, &flow.verifier).await?;
    let raw = tokens
        .id_token
        .as_deref()
        .context("token response carried no id_token")?;
    let claims = oidc::decode_id_token(raw, oidc_cfg, Some(&flow.nonce))?;

    let stores = state.stores();
    let users = stores.user();
    if let Some(existing) = users
        .get_by_oidc_identity(&oidc_cfg.issuer, &claims.subject)
        .await?
        && existing.disabled_at.is_some()
    {
        bail!("account {} is disabled", existing.id);
    }
    if !Perms::parse(&claims.perms).has(Role::Member) {
        bail!("the permission claim carries no `member`");
    }
    let user = users
        .upsert_oidc_login(OidcLogin {
            issuer: &oidc_cfg.issuer,
            subject: &claims.subject,
            email: claims.email.as_deref(),
            display_name: claims.name.as_deref(),
            perms: &claims.perms,
        })
        .await?;
    let grant_id = match tokens.refresh_token {
        Some(refresh_token) => {
            let expires_in = tokens
                .expires_in
                .and_then(|s| i64::try_from(s).ok())
                .unwrap_or(DEFAULT_EXPIRES_IN_SECS);
            Some(
                stores
                    .grant()
                    .create(NewGrant {
                        user_id: user.id,
                        kind: "session",
                        oauth_client_id: None,
                        refresh_token,
                        access_expires_at: Utc::now() + Duration::seconds(expires_in),
                    })
                    .await?,
            )
        }
        None => {
            tracing::warn!(
                "oidc login: no refresh token (offline_access refused?); the session \
                            will not refresh its permissions"
            );
            None
        }
    };
    auth::create_session(&state.db, user.id, grant_id, state.cfg.session_ttl).await
}

fn login_failed_redirect(next: &str) -> Response {
    let target = format!(
        "/login?error=oidc&next={}",
        percent_encoding::utf8_percent_encode(next, percent_encoding::NON_ALPHANUMERIC)
    );
    Redirect::to(&target).into_response()
}

fn clear_flow_and_fail(cfg: &Config, next: &str) -> Response {
    let mut response = login_failed_redirect(next);
    response
        .headers_mut()
        .insert(header::SET_COOKIE, clear_flow_cookie(cfg));
    response
}

pub(super) fn clear_flow_cookie(cfg: &Config) -> HeaderValue {
    flow_cookie_header(cfg, "", 0)
}

/// Same `HttpOnly`/`SameSite=Lax`/conditional-`Secure` shape as
/// [`super::login::set_cookie_header`], scoped to `Path=/login/oidc` (the only two routes that
/// ever need to see it) instead of `/`.
pub(super) fn flow_cookie_header(cfg: &Config, value: &str, max_age_secs: u64) -> HeaderValue {
    let secure = if cfg.base_url.starts_with("https://") {
        "; Secure"
    } else {
        ""
    };
    let raw = format!(
        "{OIDC_FLOW_COOKIE_NAME}={value}; Path=/login/oidc; HttpOnly; SameSite=Lax; \
         Max-Age={max_age_secs}{secure}"
    );
    HeaderValue::from_str(&raw)
        .unwrap_or_else(|_| HeaderValue::from_static("sy_oidc_flow=; Path=/login/oidc; Max-Age=0"))
}

pub(super) fn encode_flow(flow: &FlowState) -> String {
    // `FlowState` is three plain strings — this cannot fail in practice, and there is no
    // sensible fallback for a `Set-Cookie` value that failed to encode, so this is one of the
    // few places a `String` default (an empty flow, which just fails the next request's
    // `decode_flow`) is the right degrade rather than plumbing a `Result` through `get_oidc_start`.
    serde_json::to_vec(flow)
        .map(|bytes| URL_SAFE_NO_PAD.encode(bytes))
        .unwrap_or_default()
}

fn decode_flow(raw: &str) -> Option<FlowState> {
    let bytes = URL_SAFE_NO_PAD.decode(raw).ok()?;
    serde_json::from_slice(&bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        Config {
            base_url: "http://test.local:8080".into(),
            ..Config::for_tests()
        }
    }

    #[test]
    fn flow_state_round_trips_through_encode_decode() {
        let flow = FlowState {
            state: "s1".into(),
            verifier: Secret::for_tests("v1"),
            nonce: "n1".into(),
            next: "/runs".into(),
            mcp_grant: None,
        };
        let encoded = encode_flow(&flow);
        let decoded = decode_flow(&encoded).expect("round trips");
        assert_eq!(decoded.state, "s1");
        assert_eq!(decoded.verifier, Secret::for_tests("v1"));
        assert_eq!(decoded.nonce, "n1");
        assert_eq!(decoded.next, "/runs");
    }

    #[test]
    fn callback_query_debug_never_prints_the_code() {
        let query: OidcCallbackQuery =
            serde_json::from_value(serde_json::json!({"code": "idp-code-plain", "state": "s"}))
                .expect("query");
        assert!(query.code.is_some());
        assert!(!format!("{query:?}").contains("idp-code-plain"));
    }

    #[test]
    fn decode_flow_rejects_garbage() {
        assert!(decode_flow("not valid base64url json").is_none());
    }

    #[test]
    fn flow_cookie_header_is_http_only_and_scoped_to_login_oidc() {
        let header = flow_cookie_header(&cfg(), "abc", 600);
        let rendered = header.to_str().expect("ascii");
        assert!(rendered.contains("HttpOnly"));
        assert!(rendered.contains("Path=/login/oidc"));
        assert!(rendered.contains("Max-Age=600"));
    }
}
