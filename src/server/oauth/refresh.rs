//! `refresh_token` grant — split out of `token.rs` for the 400-line cap, per the plan's own
//! named seam.
//!
//! [`crate::store::OauthStore::rotate_refresh_token`] implements rotation and reuse detection
//! (RFC 9700 §6.1) and the family's absolute lifetime
//! ([`ABSOLUTE_FAMILY_TTL_DAYS`](crate::store::ABSOLUTE_FAMILY_TTL_DAYS) from its first issuance,
//! refused before the presented token is burned and nothing is minted, but the family is revoked
//! then — it is over): presenting an already-rotated-away (`revoked`)
//! refresh token — or losing a race to rotate it — revokes its whole family; a token presented
//! with another client's `client_id` is not rotated.
//!
//! There is **no grace window** for a retry (#76): a client that sends the same refresh token
//! again while its first request is still committing, or after losing that response, presents a
//! rotated-away token — that is reuse, the family is revoked and the user must sign in again.

use axum::response::Response;

use crate::server::state::AppState;

use super::shared::{OAuthError, token_response};
use super::token::{ACCESS_TOKEN_TTL_SECS, TokenRequest, client_id_of};

pub async fn grant(state: &AppState, req: TokenRequest) -> Result<Response, OAuthError> {
    let refresh_token = req
        .refresh_token
        .as_ref()
        .ok_or_else(|| OAuthError::bad("invalid_request", "refresh_token is required"))?;
    // A refresh token is bound to the client it was issued to (RFC 6749 §6): another client's
    // `client_id` (or one that is no uuid) rotates nothing, but a rotated-away token is reuse
    // whoever presents it.
    let client_id = client_id_of(&req)?;

    let issued = state
        .stores()
        .oauth()
        .rotate_refresh_token(refresh_token, client_id)
        .await?
        .ok_or_else(|| {
            OAuthError::bad(
                "invalid_grant",
                "unknown, reused, revoked, expired, past its absolute lifetime, or another \
                 client's refresh token",
            )
        })?;

    // `IssuedOauthToken` doesn't carry `scope` (rotation reuses the original grant's scope
    // internally but has no reason to hand it back out) — RFC 6749 §5.1 makes `scope` optional
    // in a token response when it's unchanged from the original grant, so omitting it here is
    // spec-compliant, not a shortcut.
    Ok(token_response(
        &issued.access_token,
        issued.refresh_token.as_deref(),
        ACCESS_TOKEN_TTL_SECS as i64,
        None,
    ))
}
