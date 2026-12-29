//! Server-rendered login: `GET /login`, `POST /login`, `GET /logout`. The OIDC flow — the
//! production login — is [`super::login_oidc`]; `GET /login` offers it as a button.
//!
//! **The password form is a dev/test option** (roadmap R2a/O1): it is rendered and `POST /login` is
//! served only when `SY_PASSWORD_LOGIN` is on; otherwise `POST /login` is a `404`. Password users
//! are created with `switchyard user add` and pass the same account gate as everyone else
//! (`super::principal::gate`: `member`, `disabled_at`).
//!
//! **Not an SPA view.** `/oauth/authorize` bounces an unauthenticated user here mid-flow, and
//! the auth path must not depend on `web/dist` holding a real build; server-rendering also keeps
//! the session token out of reach of JavaScript (an `HttpOnly` cookie only).
//!
//! Handlers take plain arguments so they stay testable without an axum harness;
//! `server::router` wraps each in a one-line extractor shim.

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;

use crate::config::Config;
use crate::secret::Secret;

use super::state::AppState;
use super::{auth, principal};

#[derive(Debug, Deserialize)]
pub struct LoginQuery {
    #[serde(default)]
    pub next: Option<String>,
    /// Presence (any value, including empty) means `super::login_oidc` bounced back here after
    /// a failed OIDC attempt — see that module's doc for why the failure detail itself never
    /// survives the redirect. Not surfaced anywhere except this one generic message.
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct LoginForm {
    pub email: String,
    pub password: Secret,
    #[serde(default)]
    pub next: Option<String>,
}

/// `GET /login` — the provider button, plus the password form when `SY_PASSWORD_LOGIN` is on.
pub fn get_login(cfg: &Config, next: Option<&str>, oidc_failed: bool) -> Response {
    let next = validate_next(next).unwrap_or("/");
    let error = oidc_failed.then_some("sign-in with the identity provider failed, try again");
    Html(render_login_page(cfg, next, error)).into_response()
}

/// Shared by [`get_login`] and [`post_login`]'s failure paths: the one place that decides
/// whether the login page offers the OIDC link.
fn render_login_page(cfg: &Config, next: &str, error: Option<&str>) -> String {
    let oidc_link = cfg
        .oidc
        .as_ref()
        .map(|o| (provider_label(&o.issuer), oidc_start_url(next)));
    render_page(next, error, oidc_link.as_ref(), cfg.password_login)
}

/// A short, human-readable label for the provider link — the issuer's own hostname, since
/// Decision 3 deliberately adds no separate "display name" env var for this. Falls back to the
/// generic "identity provider" for a malformed issuer, which `Config::validate` already makes
/// unreachable in practice (an issuer without a scheme never gets this far).
fn provider_label(issuer: &str) -> String {
    url::Url::parse(issuer)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_else(|| "identity provider".to_owned())
}

fn oidc_start_url(next: &str) -> String {
    format!(
        "/login/oidc/start?next={}",
        percent_encoding::utf8_percent_encode(next, percent_encoding::NON_ALPHANUMERIC)
    )
}

/// `POST /login` — only with `SY_PASSWORD_LOGIN`. argon2 verify, the account gate, then the
/// session cookie and a redirect to `next`. Every refusal — unknown user, wrong password,
/// disabled, no `member` — re-renders the form with the same generic message.
pub async fn post_login(state: &AppState, form: LoginForm) -> Response {
    let cfg = &state.cfg;
    if !cfg.password_login {
        return StatusCode::NOT_FOUND.into_response();
    }
    let next = validate_next(form.next.as_deref())
        .unwrap_or("/")
        .to_owned();

    let user = match state
        .stores()
        .user()
        .verify_password(&form.email, &form.password)
        .await
    {
        Ok(Some(user)) if principal::gate(&user, cfg.perms_ttl, cfg.password_login).is_some() => {
            user
        }
        Ok(_) => {
            return (
                StatusCode::UNAUTHORIZED,
                Html(render_login_page(
                    cfg,
                    &next,
                    Some("invalid email or password"),
                )),
            )
                .into_response();
        }
        Err(e) => {
            tracing::error!(error = %e, "login: password verification failed");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Html(render_login_page(
                    cfg,
                    &next,
                    Some("something went wrong, try again"),
                )),
            )
                .into_response();
        }
    };

    let cookie_value = match auth::create_session(&state.db, user.id, None, cfg.session_ttl).await {
        Ok(v) => v,
        Err(e) => {
            tracing::error!(error = %e, "login: session creation failed");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Html(render_login_page(
                    cfg,
                    &next,
                    Some("something went wrong, try again"),
                )),
            )
                .into_response();
        }
    };

    let mut response = Redirect::to(&next).into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        set_cookie_header(cfg, &cookie_value, cfg.session_ttl.as_secs()),
    );
    response
}

/// `GET /logout` — best-effort delete of the session and its grant, clears the cookie,
/// redirects to `/login`. Idempotent.
pub async fn get_logout(state: &AppState, cookie_header: Option<&str>) -> Response {
    let cfg = &state.cfg;
    if let Some(token) =
        cookie_header.and_then(|h| auth::cookie_value(h, auth::SESSION_COOKIE_NAME))
        && let Err(e) = auth::delete_session(state, token).await
    {
        tracing::warn!(error = %e, "logout: failed to delete session row");
    }

    let mut response = Redirect::to("/login").into_response();
    response
        .headers_mut()
        .insert(header::SET_COOKIE, set_cookie_header(cfg, "", 0));
    response
}

/// Builds the `Set-Cookie` value: `HttpOnly`, `SameSite=Lax` always; `Secure` whenever
/// `cfg.base_url` is `https://` — checked against the server's own configured origin
/// rather than a per-request, spoofable `X-Forwarded-Proto` header, since this decision is
/// security-relevant (an attacker who can flip it downgrades the cookie).
///
/// `pub(super)`: `super::login_oidc` sets this exact session cookie on a successful callback,
/// same as the password path does here — one function, so the two can never drift apart.
pub(super) fn set_cookie_header(cfg: &Config, value: &str, max_age_secs: u64) -> HeaderValue {
    let secure = if cfg.base_url.starts_with("https://") {
        "; Secure"
    } else {
        ""
    };
    let raw = format!(
        "{}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age_secs}{secure}",
        auth::SESSION_COOKIE_NAME
    );
    // `value` is either empty (clearing the cookie) or `auth::new_token()`'s base64url
    // output, and every other component is a fixed literal — always valid header bytes.
    HeaderValue::from_str(&raw)
        .unwrap_or_else(|_| HeaderValue::from_static("sy_session=; Path=/; Max-Age=0"))
}

/// Accepts only a same-site absolute path: starts with a single `/`, not `//` (a
/// protocol-relative URL), not `/\` (some browsers treat a leading backslash as a second
/// slash), and contains no `://` (an absolute URL with a scheme). Anything else falls back
/// to `/` at the call site rather than being an error — a malformed `next=` should degrade
/// to "go to the dashboard", not fail the login.
pub fn validate_next(next: Option<&str>) -> Option<&str> {
    let n = next?.trim();
    // A browser drops tabs and newlines from a URL, so `/\t/evil.com` would become the
    // protocol-relative `//evil.com`: no control character passes.
    let looks_safe = n.starts_with('/')
        && !n.starts_with("//")
        && !n.starts_with("/\\")
        && !n.contains("://")
        && !n.chars().any(char::is_control);
    looks_safe.then_some(n)
}

/// `oidc_link` is `Some((provider_label, start_url))` when a provider is configured; the
/// password form follows only when `password_form` (`SY_PASSWORD_LOGIN`) is on.
fn render_page(
    next: &str,
    error: Option<&str>,
    oidc_link: Option<&(String, String)>,
    password_form: bool,
) -> String {
    let error_html = match error {
        Some(e) => format!(r#"<p class="error">{}</p>"#, super::html::escape(e)),
        None => String::new(),
    };
    let oidc_html = match oidc_link {
        Some((label, url)) => format!(
            r#"<a class="oidc-btn" href="{}">Sign in with {}</a>"#,
            super::html::escape(url),
            super::html::escape(label)
        ),
        None => String::new(),
    };
    let form_html = if password_form {
        let divider = if oidc_link.is_some() {
            r#"<p class="divider">or (development login)</p>"#
        } else {
            ""
        };
        format!(
            r#"{divider}<form method="post" action="/login">
  <input type="hidden" name="next" value="{next}">
  <label>Email<input type="email" name="email" required autofocus></label>
  <label>Password<input type="password" name="password" required></label>
  <button type="submit">Sign in</button>
</form>"#,
            next = super::html::escape(next),
        )
    } else if oidc_link.is_none() {
        r#"<p class="error">No login is configured on this server.</p>"#.to_owned()
    } else {
        String::new()
    };
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Sign in — switchyard</title>
<link rel="stylesheet" href="/static/auth.css">
</head>
<body>
<main>
<h1>switchyard</h1>
<p class="sub">Sign in to manage your endpoints</p>
{error_html}
{oidc_html}
{form_html}
</main>
</body>
</html>
"#
    )
}

#[cfg(test)]
#[path = "login_tests.rs"]
mod tests;
