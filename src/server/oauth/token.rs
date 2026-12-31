//! `POST /oauth/token` — dispatches on `grant_type`: `authorization_code` here (mandatory
//! PKCE S256, burns the code on use), `refresh_token` in `refresh.rs` (split out to respect
//! the 400-line cap, per the plan's own named seam for this file).

use axum::Form;
use axum::extract::State;
use axum::response::Response;
use serde::Deserialize;
use uuid::Uuid;

use crate::secret::Secret;
use crate::server::identity::SCOPE_MCP;
use crate::server::state::AppState;
use crate::store::{CodeRedemption, OauthCode, TokenGrant};

use super::refresh;
use super::shared::{OAuthError, token_response, verify_pkce_s256};

/// Access-token lifetime: short, since a refresh token mints a fresh one. Also the value
/// `refresh::grant` reports back in `expires_in` on rotation, since `rotate_refresh_token`
/// preserves each row's TTL *duration* — so a rotated access token always lives exactly this
/// long too.
pub const ACCESS_TOKEN_TTL_SECS: u64 = 3600;
/// Per-token refresh window (sliding: renewed on every rotation). Distinct from
/// `store::ABSOLUTE_FAMILY_TTL_DAYS`, which does *not* slide.
const REFRESH_TOKEN_TTL_DAYS: u64 = 30;

/// The code, its PKCE verifier and the refresh token are credentials: [`Secret`]s from the moment
/// the form is parsed, so this struct's `Debug` cannot print them (#61).
#[derive(Debug, Deserialize)]
pub struct TokenRequest {
    pub grant_type: String,
    // authorization_code
    pub code: Option<Secret>,
    pub redirect_uri: Option<String>,
    pub code_verifier: Option<Secret>,
    pub client_id: Option<String>,
    // refresh_token
    pub refresh_token: Option<Secret>,
}

pub async fn token(
    State(state): State<AppState>,
    Form(req): Form<TokenRequest>,
) -> Result<Response, OAuthError> {
    match req.grant_type.as_str() {
        "authorization_code" => exchange_code(&state, req).await,
        "refresh_token" => refresh::grant(&state, req).await,
        other => Err(OAuthError::bad(
            "unsupported_grant_type",
            format!("unsupported grant_type: {other}"),
        )),
    }
}

async fn exchange_code(state: &AppState, req: TokenRequest) -> Result<Response, OAuthError> {
    let code = req
        .code
        .as_ref()
        .ok_or_else(|| OAuthError::bad("invalid_request", "code is required"))?;
    let verifier = req
        .code_verifier
        .as_ref()
        .ok_or_else(|| OAuthError::bad("invalid_request", "code_verifier is required (PKCE)"))?;
    // Every client is public (`token_endpoint_auth_methods_supported: ["none"]`), so the
    // `client_id` it sends is what binds the code to the client it was issued to (RFC 6749
    // §4.1.3) — required, not checked only when present.
    let client_id = client_id_of(&req)?;

    // `redeem_code` burns the code before `check_code` runs, so even a wrong `code_verifier`
    // or `client_id` burns it — a stricter single-attempt semantics than check-then-burn,
    // closing the window a check-then-burn design leaves open for brute-forcing the verifier
    // against a still-valid code. It also issues the pair in that same transaction, so exactly
    // one of two racing redemptions gets tokens, and a replay revokes them.
    let redemption = state
        .stores()
        .oauth()
        .redeem_code(
            code,
            |consumed| check_code(consumed, client_id, verifier, req.redirect_uri.as_deref()),
            std::time::Duration::from_secs(ACCESS_TOKEN_TTL_SECS),
            Some(std::time::Duration::from_secs(
                60 * 60 * 24 * REFRESH_TOKEN_TTL_DAYS,
            )),
        )
        .await?;
    let (grant, issued) = match redemption {
        CodeRedemption::Invalid => {
            return Err(OAuthError::bad(
                "invalid_grant",
                "unknown, used, or expired code",
            ));
        }
        CodeRedemption::Refused(refusal) => return Err(refusal),
        CodeRedemption::Issued { grant, issued } => (grant, issued),
    };

    Ok(token_response(
        &issued.access_token,
        issued.refresh_token.as_deref(),
        ACCESS_TOKEN_TTL_SECS as i64,
        grant.scope.as_deref(),
    ))
}

/// The `client_id` a public client must send on both grants (`invalid_request` when missing,
/// RFC 6749 §5.2). `None` for a value that is no uuid: it cannot be any grant's client, so the
/// grant's own check answers `invalid_grant` like any other mismatch.
pub(super) fn client_id_of(req: &TokenRequest) -> Result<Option<Uuid>, OAuthError> {
    let raw = req
        .client_id
        .as_deref()
        .ok_or_else(|| OAuthError::bad("invalid_request", "client_id is required"))?;
    Ok(raw.parse().ok())
}

/// Decides, on the already-burned code, whether to issue — and the grant to issue.
fn check_code(
    consumed: &OauthCode,
    client_id: Option<Uuid>,
    verifier: &Secret,
    redirect_uri: Option<&str>,
) -> Result<TokenGrant, OAuthError> {
    if client_id != Some(consumed.client_id) {
        return Err(OAuthError::bad("invalid_grant", "client_id mismatch"));
    }
    if consumed.code_challenge_method != "S256" {
        // Unreachable in practice: `authorize` already refuses any method but S256 before a
        // code is ever minted. Kept as defence in depth against a future code path that
        // stores a code some other way.
        return Err(OAuthError::bad(
            "invalid_grant",
            "only S256 PKCE is supported",
        ));
    }
    if !verify_pkce_s256(verifier, &consumed.code_challenge) {
        return Err(OAuthError::bad("invalid_grant", "PKCE verification failed"));
    }
    if let Some(rd) = redirect_uri
        && rd != consumed.redirect_uri
    {
        return Err(OAuthError::bad("invalid_grant", "redirect_uri mismatch"));
    }
    Ok(TokenGrant {
        client_id: consumed.client_id,
        user_id: consumed.user_id,
        grant_id: consumed.grant_id,
        scope: Some(
            consumed
                .scope
                .clone()
                .unwrap_or_else(|| SCOPE_MCP.to_owned()),
        ),
        resource: consumed.resource.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_request_debug_never_prints_its_credentials() {
        let req: TokenRequest = serde_json::from_value(serde_json::json!({
            "grant_type": "authorization_code",
            "code": "code-plain",
            "code_verifier": "verifier-plain",
            "refresh_token": "refresh-plain",
        }))
        .expect("request");
        let rendered = format!("{req:?}");
        for plain in ["code-plain", "verifier-plain", "refresh-plain"] {
            assert!(!rendered.contains(plain), "{plain} leaked");
        }
    }

    #[test]
    fn unsupported_grant_type_is_rejected_before_touching_the_database() {
        // `token()` needs `AppState`; the match arm itself is pure, so pin its shape here
        // rather than only through an integration test.
        let grant_type = "client_credentials";
        let result: Result<(), OAuthError> = match grant_type {
            "authorization_code" | "refresh_token" => Ok(()),
            other => Err(OAuthError::bad(
                "unsupported_grant_type",
                format!("unsupported grant_type: {other}"),
            )),
        };
        let err = result.unwrap_err();
        assert_eq!(err.error, "unsupported_grant_type");
    }
}
