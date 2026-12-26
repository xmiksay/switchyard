//! The MCP grant (identity §2, roadmap 2b): when a signed-in OIDC user approves an MCP client at
//! the OAuth consent screen, switchyard runs its own, separate OIDC round with the login IdP to
//! obtain a refresh token just for that client — never a copy of the session's. Codes and tokens
//! issued on the consent point at the grant (`grant_id`), so revoking it, or `invalid_grant` on
//! its refresh, ends that client's access at once; each refresh re-reads the permission claim.
//!
//! The round first tries `prompt=none` (the user is signed in at the IdP, so no screen); on
//! `login_required` / `interaction_required` / `consent_required` it retries once
//! interactively. It returns through the one registered redirect URI, `/login/oidc/callback`,
//! told apart by the flow cookie (R2b/T7). The ID token must name the same `(iss, sub)` as the
//! session that approved; anything else is `access_denied` to the client and no grant is made.

use anyhow::{Context, bail};
use axum::http::header;
use axum::response::{IntoResponse, Redirect, Response};
use chrono::{Duration, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::authz::{Perms, Role};
use crate::config::OidcConfig;
use crate::store::{ConsentRequest, NewGrant};

use super::identity::SCOPE_MCP;
use super::login_oidc::{
    FLOW_TTL_SECS, FlowState, OidcCallbackQuery, clear_flow_cookie, encode_flow, flow_cookie_header,
};
use super::oauth::issue_code_and_redirect;
use super::state::AppState;
use super::{auth, oidc};

/// When the IdP does not say how long the access token lives.
const DEFAULT_EXPIRES_IN_SECS: i64 = 300;

/// What the flow cookie carries for a grant round.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpGrantRound {
    pub consent_request_id: Uuid,
    pub user_id: Uuid,
    /// The interactive retry has already been made.
    pub interactive: bool,
}

/// Starts (or retries interactively) the grant round for `request_id`, approved by `user_id`.
pub async fn start(
    state: &AppState,
    oidc_cfg: &OidcConfig,
    round: McpGrantRound,
    login_hint: Option<&str>,
) -> Response {
    let interactive = round.interactive;
    start_round(state, oidc_cfg, interactive, login_hint, |flow| {
        flow.mcp_grant = Some(round);
    })
    .await
}

/// Redirects to the login IdP for the MCP grant round (`prompt=none` unless `interactive`).
/// `mark` says which round the flow is.
pub(super) async fn start_round(
    state: &AppState,
    oidc_cfg: &OidcConfig,
    interactive: bool,
    login_hint: Option<&str>,
    mark: impl FnOnce(&mut FlowState),
) -> Response {
    let discovery = match oidc::discover(&state.http, &oidc_cfg.issuer).await {
        Ok(d) => d,
        Err(e) => {
            tracing::error!(error = %e, "grant round: discovery failed");
            return (
                axum::http::StatusCode::BAD_GATEWAY,
                "identity provider unavailable",
            )
                .into_response();
        }
    };
    let pkce = oidc::generate_pkce();
    let prompt = (!interactive).then_some("none");
    let mut flow = FlowState {
        state: auth::new_token(),
        verifier: pkce.verifier,
        nonce: auth::new_token(),
        next: "/".to_owned(),
        mcp_grant: None,
    };
    mark(&mut flow);
    let url = match oidc::authorize_url(
        &discovery,
        oidc_cfg,
        &flow.state,
        &pkce.challenge,
        &flow.nonce,
        prompt,
        login_hint,
    ) {
        Ok(u) => u,
        Err(e) => {
            tracing::error!(error = %e, "grant round: building the authorize url failed");
            return (
                axum::http::StatusCode::BAD_GATEWAY,
                "identity provider unavailable",
            )
                .into_response();
        }
    };
    let mut response = Redirect::to(url.as_str()).into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        flow_cookie_header(&state.cfg, &encode_flow(&flow), FLOW_TTL_SECS),
    );
    response
}

/// `/login/oidc/callback` for a grant round.
pub(super) async fn callback(
    state: &AppState,
    oidc_cfg: &OidcConfig,
    query: OidcCallbackQuery,
    flow: &FlowState,
    round: McpGrantRound,
    cookie_header: Option<&str>,
) -> Response {
    // The browser finishing the round must still be the session that approved.
    let session = match cookie_header.and_then(|h| auth::cookie_value(h, auth::SESSION_COOKIE_NAME))
    {
        Some(token) => auth::resolve_session(state, token).await.ok().flatten(),
        None => None,
    };
    if session.is_none_or(|c| c.id() != round.user_id) {
        tracing::warn!("mcp grant: the round did not come back to the approving session");
        return with_cleared_flow(state, Redirect::to("/login").into_response());
    }
    // Before anything acts on the answer — an error too: a callback this flow did not cause
    // (a forged `?error=`) is ignored, never allowed to deny the consent or restart the round.
    if query.state.as_deref() != Some(flow.state.as_str()) {
        tracing::warn!("mcp grant: state did not match the flow cookie");
        return (axum::http::StatusCode::BAD_REQUEST, "state mismatch").into_response();
    }
    let stores = state.stores();
    let oauth = stores.oauth();
    let Ok(Some(req)) = oauth.get_consent_request(round.consent_request_id).await else {
        tracing::warn!("mcp grant: consent request gone");
        return with_cleared_flow(state, Redirect::to("/").into_response());
    };
    // Same liveness rule as the consent screen: the flow cookie carries no server-side age, so a
    // round returning (or replayed) after the request expired must not mint a grant.
    if req.expires_at <= Utc::now() {
        tracing::warn!("mcp grant: consent request expired before the round returned");
        return finish_denied(state, &req).await;
    }
    if let Some(err) = query.error.as_deref() {
        let retryable = matches!(
            err,
            "login_required" | "interaction_required" | "consent_required"
        );
        if retryable && !round.interactive {
            let hint = user_email(state, round.user_id).await;
            return start(
                state,
                oidc_cfg,
                McpGrantRound {
                    interactive: true,
                    ..round
                },
                hint.as_deref(),
            )
            .await;
        }
        tracing::warn!(provider_error = %err, "mcp grant: the IdP refused the round");
        return finish_denied(state, &req).await;
    }
    let Some(code) = query.code.as_deref() else {
        return finish_denied(state, &req).await;
    };
    match complete(state, oidc_cfg, code, flow, &round, &req).await {
        Ok(grant_id) => {
            let scope = req.scope.clone().unwrap_or_else(|| SCOPE_MCP.to_owned());
            if let Err(e) = oauth
                .grant_consent(
                    round.user_id,
                    req.client_id,
                    &scope,
                    req.resource.as_deref(),
                    Some(grant_id),
                )
                .await
            {
                tracing::error!(error = %e, "mcp grant: remembering the consent failed");
            }
            let _ = oauth.delete_consent_request(req.id).await;
            let response = issue_code_and_redirect(
                state,
                req.client_id,
                round.user_id,
                &req.redirect_uri,
                &req.code_challenge,
                &req.code_challenge_method,
                &scope,
                req.resource.clone(),
                req.state.as_deref(),
                Some(grant_id),
            )
            .await
            .unwrap_or_else(IntoResponse::into_response);
            with_cleared_flow(state, response)
        }
        Err(e) => {
            tracing::warn!(error = %e, "mcp grant: refused");
            finish_denied(state, &req).await
        }
    }
}

/// Exchanges the code, checks the identity is the approving session's, refreshes the snapshot
/// and stores the grant.
async fn complete(
    state: &AppState,
    oidc_cfg: &OidcConfig,
    code: &str,
    flow: &FlowState,
    round: &McpGrantRound,
    req: &ConsentRequest,
) -> anyhow::Result<Uuid> {
    let (refresh_token, access_expires_at) =
        exchange_for_grant(state, oidc_cfg, code, flow, round.user_id).await?;
    Ok(state
        .stores()
        .grant()
        .create(NewGrant {
            user_id: round.user_id,
            kind: "mcp",
            oauth_client_id: Some(req.client_id),
            refresh_token,
            access_expires_at,
        })
        .await?)
}

/// A grant round's code exchanged: the ID token names `user_id`'s own `(iss, sub)`, the account
/// may still delegate (not disabled, `member`), its permission snapshot is refreshed — and the
/// refresh token the grant will hold, with when its access token expires.
pub(super) async fn exchange_for_grant(
    state: &AppState,
    oidc_cfg: &OidcConfig,
    code: &str,
    flow: &FlowState,
    user_id: Uuid,
) -> anyhow::Result<(crate::secret::Secret, chrono::DateTime<Utc>)> {
    let discovery = oidc::discover(&state.http, &oidc_cfg.issuer).await?;
    let tokens =
        oidc::exchange_code(&state.http, &discovery, oidc_cfg, code, &flow.verifier).await?;
    let raw = tokens.id_token.as_deref().context("no id_token")?;
    let claims = oidc::decode_id_token(raw, oidc_cfg, Some(&flow.nonce))?;
    let stores = state.stores();
    let user = stores
        .user()
        .get_by_id(user_id)
        .await?
        .context("the approving user is gone")?;
    if user.oidc_issuer.as_deref() != Some(oidc_cfg.issuer.as_str())
        || user.oidc_subject.as_deref() != Some(claims.subject.as_str())
    {
        bail!("the IdP signed in someone other than the approving user");
    }
    if user.disabled_at.is_some() || !Perms::parse(&claims.perms).has(Role::Member) {
        bail!("the account may not delegate");
    }
    stores
        .user()
        .set_permissions(user.id, &claims.perms)
        .await?;
    let refresh_token = tokens
        .refresh_token
        .context("no refresh token (offline_access refused?)")?;
    let expires_in = tokens
        .expires_in
        .and_then(|s| i64::try_from(s).ok())
        .unwrap_or(DEFAULT_EXPIRES_IN_SECS);
    Ok((refresh_token, Utc::now() + Duration::seconds(expires_in)))
}

pub(super) async fn user_email(state: &AppState, user_id: Uuid) -> Option<String> {
    state
        .stores()
        .user()
        .get_by_id(user_id)
        .await
        .ok()
        .flatten()
        .and_then(|u| u.email)
}

/// `access_denied` to the client (RFC 6749 §4.1.2.1); the request is consumed.
async fn finish_denied(state: &AppState, req: &ConsentRequest) -> Response {
    let _ = state.stores().oauth().delete_consent_request(req.id).await;
    let sep = if req.redirect_uri.contains('?') {
        '&'
    } else {
        '?'
    };
    let mut target = format!("{}{sep}error=access_denied", req.redirect_uri);
    if let Some(st) = req.state.as_deref().filter(|s| !s.is_empty()) {
        target.push_str(&format!(
            "&state={}",
            percent_encoding::utf8_percent_encode(st, percent_encoding::NON_ALPHANUMERIC)
        ));
    }
    with_cleared_flow(state, Redirect::to(&target).into_response())
}

pub(super) fn with_cleared_flow(state: &AppState, mut response: Response) -> Response {
    response
        .headers_mut()
        .append(header::SET_COOKIE, clear_flow_cookie(&state.cfg));
    response
}
