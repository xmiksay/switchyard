//! The trigger grant (identity §4, roadmap Fáze 3): a signed-in OIDC user explicitly lets their
//! personal hooks and schedules act as them. Like the MCP grant, it is its own OIDC round with
//! the login IdP (`prompt=none`, then interactively; the one callback URI, told apart by the flow
//! cookie) storing a refresh token of its own — never a copy of the session's. One per user
//! (`ux_grants_trigger`): a new round replaces the old grant; revoking it (`DELETE
//! /api/grants/{id}`) stops every personal trigger's delegation at once.
//!
//! Only a personal trigger of its owner uses it (`server::triggers::fire`); a space trigger never
//! delegates.

use axum::response::{IntoResponse, Redirect, Response};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::config::OidcConfig;
use crate::store::NewGrant;

use super::auth;
use super::login_oidc::{FlowState, OidcCallbackQuery};
use super::mcp_grant::{exchange_for_grant, start_round, user_email, with_cleared_flow};
use super::state::AppState;

/// Where the SPA shows the grant.
const DONE: &str = "/mcp-clients?trigger_grant=granted";
const FAILED: &str = "/mcp-clients?trigger_grant=failed";

/// What the flow cookie carries for a trigger grant round.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TriggerGrantRound {
    pub user_id: Uuid,
    /// The interactive retry has already been made.
    pub interactive: bool,
}

/// Starts (or retries interactively) the round for `user_id`.
pub async fn start(
    state: &AppState,
    oidc_cfg: &OidcConfig,
    round: TriggerGrantRound,
    login_hint: Option<&str>,
) -> Response {
    let interactive = round.interactive;
    start_round(state, oidc_cfg, interactive, login_hint, |flow| {
        flow.trigger_grant = Some(round);
    })
    .await
}

/// `/login/oidc/callback` for a trigger grant round.
pub(super) async fn callback(
    state: &AppState,
    oidc_cfg: &OidcConfig,
    query: OidcCallbackQuery,
    flow: &FlowState,
    round: TriggerGrantRound,
    cookie_header: Option<&str>,
) -> Response {
    // The browser finishing the round must still be the session that asked.
    let session = match cookie_header.and_then(|h| auth::cookie_value(h, auth::SESSION_COOKIE_NAME))
    {
        Some(token) => auth::resolve_session(state, token).await.ok().flatten(),
        None => None,
    };
    if session.is_none_or(|c| c.id() != round.user_id) {
        tracing::warn!("trigger grant: the round did not come back to the asking session");
        return with_cleared_flow(state, Redirect::to("/login").into_response());
    }
    if let Some(err) = query.error.as_deref() {
        let retryable = matches!(
            err,
            "login_required" | "interaction_required" | "consent_required"
        );
        if retryable && !round.interactive {
            let hint = user_email(state, round.user_id).await;
            let again = TriggerGrantRound {
                interactive: true,
                ..round
            };
            return start(state, oidc_cfg, again, hint.as_deref()).await;
        }
        tracing::warn!(provider_error = %err, "trigger grant: the IdP refused the round");
        return with_cleared_flow(state, Redirect::to(FAILED).into_response());
    }
    let (Some(code), Some(returned)) = (query.code.as_deref(), query.state.as_deref()) else {
        return with_cleared_flow(state, Redirect::to(FAILED).into_response());
    };
    if returned != flow.state {
        tracing::warn!("trigger grant: state did not match the flow cookie");
        return with_cleared_flow(state, Redirect::to(FAILED).into_response());
    }
    let target = match complete(state, oidc_cfg, code, flow, round.user_id).await {
        Ok(_) => DONE,
        Err(e) => {
            tracing::warn!(error = %e, "trigger grant: refused");
            FAILED
        }
    };
    with_cleared_flow(state, Redirect::to(target).into_response())
}

/// Stores the new grant in place of the user's previous one.
async fn complete(
    state: &AppState,
    oidc_cfg: &OidcConfig,
    code: &str,
    flow: &FlowState,
    user_id: Uuid,
) -> anyhow::Result<Uuid> {
    let (refresh_token, access_expires_at) =
        exchange_for_grant(state, oidc_cfg, code, flow, user_id).await?;
    let grants = state.stores().grant();
    if let Some(old) = grants.trigger_of(user_id).await? {
        state.tokens.purge_grant(old.id);
        grants.delete(old.id).await?;
    }
    Ok(grants
        .create(NewGrant {
            user_id,
            kind: "trigger",
            oauth_client_id: None,
            refresh_token,
            access_expires_at,
        })
        .await?)
}
