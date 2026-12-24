//! [`OAuthTokenEndpoint`]: the OAuth 2.0 token-endpoint client (`application/x-www-form-urlencoded`)
//! behind [`TokenExchanger`] — Entra OBO, RFC 8693 token exchange and client credentials.
//!
//! Which `reqwest::Client` it uses is the caller's choice (T9): the login IdP is operator
//! configuration and goes through the plain client; an external app's token endpoint goes
//! through the SSRF-guarded one.

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::Value;

use super::{ClientCredentials, ExchangeError, IssuedToken, TokenExchanger, TokenGrant};
use crate::secret::Secret;

const JWT_BEARER: &str = "urn:ietf:params:oauth:grant-type:jwt-bearer";
const TOKEN_EXCHANGE: &str = "urn:ietf:params:oauth:grant-type:token-exchange";
const ACCESS_TOKEN_TYPE: &str = "urn:ietf:params:oauth:token-type:access_token";
const CLIENT_ASSERTION_TYPE: &str = "urn:ietf:params:oauth:client-assertion-type:jwt-bearer";

pub struct OAuthTokenEndpoint {
    http: reqwest::Client,
}

impl OAuthTokenEndpoint {
    pub fn new(http: reqwest::Client) -> Self {
        Self { http }
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    expires_in: Option<u64>,
}

#[async_trait]
impl TokenExchanger for OAuthTokenEndpoint {
    async fn exchange(
        &self,
        token_endpoint: &url::Url,
        client: &ClientCredentials,
        grant: &TokenGrant,
    ) -> Result<IssuedToken, ExchangeError> {
        let mut form: Vec<(&str, String)> = Vec::new();
        match grant {
            TokenGrant::Obo { assertion, scope } => {
                form.push(("grant_type", JWT_BEARER.into()));
                form.push(("assertion", assertion.expose_for_token_request().into()));
                form.push(("requested_token_use", "on_behalf_of".into()));
                form.push(("scope", scope.clone()));
            }
            TokenGrant::TokenExchange {
                subject_token,
                audience,
                scope,
            } => {
                form.push(("grant_type", TOKEN_EXCHANGE.into()));
                form.push((
                    "subject_token",
                    subject_token.expose_for_token_request().into(),
                ));
                form.push(("subject_token_type", ACCESS_TOKEN_TYPE.into()));
                form.push(("requested_token_type", ACCESS_TOKEN_TYPE.into()));
                if let Some(audience) = audience {
                    form.push(("audience", audience.clone()));
                }
                if !scope.is_empty() {
                    form.push(("scope", scope.clone()));
                }
            }
            TokenGrant::ClientCredentials { scope } => {
                form.push(("grant_type", "client_credentials".into()));
                if !scope.is_empty() {
                    form.push(("scope", scope.clone()));
                }
            }
        }
        let mut request = self.http.post(token_endpoint.clone());
        match client {
            ClientCredentials::Secret { client_id, secret } => {
                let header = secret
                    .clone()
                    .into_basic_auth_header(client_id)
                    .map_err(|e| ExchangeError::Other(e.to_string()))?;
                request = request.header(reqwest::header::AUTHORIZATION, header);
                form.push(("client_id", client_id.clone()));
            }
            ClientCredentials::Federated {
                client_id,
                assertion_file,
            } => {
                let assertion = tokio::fs::read_to_string(assertion_file)
                    .await
                    .map_err(|e| {
                        ExchangeError::Other(format!("reading the federated token file: {e}"))
                    })?;
                form.push(("client_id", client_id.clone()));
                form.push(("client_assertion_type", CLIENT_ASSERTION_TYPE.into()));
                form.push(("client_assertion", assertion.trim().to_owned()));
            }
        }
        let response = request.form(&form).send().await.map_err(|e| {
            ExchangeError::Other(format!("token endpoint unreachable: {}", e.without_url()))
        })?;
        let status = response.status();
        if !status.is_success() {
            let body: Value = response.json().await.unwrap_or(Value::Null);
            return Err(classify(status, &body));
        }
        let body: TokenResponse = response
            .json()
            .await
            .map_err(|_| ExchangeError::Other("token endpoint response is not a token".into()))?;
        Ok(IssuedToken {
            access_token: Secret::from_raw(body.access_token),
            expires_in: body.expires_in,
        })
    }
}

/// Only the `error` code and the `claims` challenge ever leave this function — never the rest of
/// the body, which can echo the assertion.
fn classify(status: reqwest::StatusCode, body: &Value) -> ExchangeError {
    let code = body.get("error").and_then(Value::as_str).unwrap_or("");
    match code {
        "invalid_grant" => {
            // Entra reports a missing consent or an MFA step-up as invalid_grant with a suberror
            // or a claims challenge; the claims challenge is what the client needs to recover.
            let claims = body
                .get("claims")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let suberror = body.get("suberror").and_then(Value::as_str).unwrap_or("");
            if suberror == "consent_required" {
                ExchangeError::ConsentRequired
            } else if claims.is_some() {
                ExchangeError::InteractionRequired { claims }
            } else {
                ExchangeError::InvalidGrant
            }
        }
        "interaction_required" | "login_required" => ExchangeError::InteractionRequired {
            claims: body
                .get("claims")
                .and_then(Value::as_str)
                .map(str::to_owned),
        },
        "consent_required" => ExchangeError::ConsentRequired,
        "" => ExchangeError::Other(format!("token endpoint returned {status}")),
        other => ExchangeError::Other(format!("token endpoint returned {status} {other}")),
    }
}

/// The `token_endpoint` from `{issuer}/.well-known/openid-configuration`.
pub async fn discover_token_endpoint(
    http: &reqwest::Client,
    issuer: &str,
) -> Result<url::Url, ExchangeError> {
    #[derive(Deserialize)]
    struct Discovery {
        token_endpoint: String,
    }
    let url = format!(
        "{}/.well-known/openid-configuration",
        issuer.trim_end_matches('/')
    );
    let discovery: Discovery = http
        .get(&url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| ExchangeError::Other(format!("discovery failed: {}", e.without_url())))?
        .json()
        .await
        .map_err(|_| ExchangeError::Other("discovery document is malformed".into()))?;
    let endpoint = url::Url::parse(&discovery.token_endpoint)
        .map_err(|_| ExchangeError::Other("discovery names an invalid token endpoint".into()))?;
    if !crate::config::is_tls_or_loopback(endpoint.as_str()) {
        return Err(ExchangeError::Other(
            "token endpoint must be https (or loopback http)".into(),
        ));
    }
    Ok(endpoint)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn classifies_idp_errors_without_leaking_the_body() {
        let s = reqwest::StatusCode::BAD_REQUEST;
        assert_eq!(
            classify(s, &json!({"error": "invalid_grant"})),
            ExchangeError::InvalidGrant
        );
        assert_eq!(
            classify(
                s,
                &json!({"error": "interaction_required", "claims": "{\"x\":1}"})
            ),
            ExchangeError::InteractionRequired {
                claims: Some("{\"x\":1}".into())
            }
        );
        assert_eq!(
            classify(
                s,
                &json!({"error": "invalid_grant", "suberror": "consent_required"})
            ),
            ExchangeError::ConsentRequired
        );
        assert_eq!(
            classify(s, &json!({"error": "consent_required"})),
            ExchangeError::ConsentRequired
        );
        let other = classify(
            s,
            &json!({"error": "invalid_client", "error_description": "secret abc"}),
        );
        assert!(!other.to_string().contains("abc"));
    }
}
