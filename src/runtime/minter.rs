//! [`Minter`]: process-wide minting state — the token cache, the token-endpoint clients and the
//! source of the caller's own tokens. One per server; every run's `RunCredentials` shares it.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use tokio::sync::OnceCell;

use crate::credential::exchange::OAuthTokenEndpoint;
use crate::credential::{Delegation, DelegationError, SubjectTokens, TokenCache, exchange};
use crate::secret::Secret;

use super::credentials::transient;

/// The login IdP as a client app (`login`, synthesised from `SY_OIDC_*`).
#[derive(Clone)]
pub struct LoginApp {
    pub issuer: String,
    pub client_id: String,
    pub client_secret: Secret,
}

/// Process-wide minting state: the token cache, the token-endpoint clients and the source of the
/// caller's own tokens. One per server.
pub struct Minter {
    pub cache: Arc<TokenCache>,
    pub login: Option<LoginApp>,
    /// The login IdP's token endpoint and discovery (operator configuration — plain client).
    pub login_http: reqwest::Client,
    pub login_exchanger: Arc<OAuthTokenEndpoint>,
    /// External apps' token endpoints and discovery (SSRF-guarded client, R2b/T9).
    pub app_http: reqwest::Client,
    pub app_exchanger: Arc<OAuthTokenEndpoint>,
    pub subject_tokens: Arc<dyn SubjectTokens>,
    pub federated_token_file: Option<PathBuf>,
    login_endpoint: OnceCell<url::Url>,
}

/// No caller tokens at all (the CLI, tests): every delegation is `no_user_assertion`.
pub struct NoSubjectTokens;

#[async_trait]
impl SubjectTokens for NoSubjectTokens {
    async fn is_live(&self, _: &Delegation) -> Result<bool, DelegationError> {
        Ok(false)
    }
    async fn subject_token(&self, _: &Delegation) -> Result<Secret, DelegationError> {
        Err(DelegationError::NoUserAssertion)
    }
}

impl Minter {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cache: Arc<TokenCache>,
        login: Option<LoginApp>,
        login_http: reqwest::Client,
        app_http: reqwest::Client,
        subject_tokens: Arc<dyn SubjectTokens>,
        federated_token_file: Option<PathBuf>,
    ) -> Self {
        Self {
            cache,
            login,
            login_exchanger: Arc::new(exchange::OAuthTokenEndpoint::new(login_http.clone())),
            login_http,
            app_exchanger: Arc::new(exchange::OAuthTokenEndpoint::new(app_http.clone())),
            app_http,
            subject_tokens,
            federated_token_file,
            login_endpoint: OnceCell::new(),
        }
    }

    /// A minter that can only use stored tokens (the CLI and unit tests).
    pub fn offline() -> Self {
        let http = reqwest::Client::new();
        Self::new(
            Arc::new(TokenCache::new()),
            None,
            http.clone(),
            http,
            Arc::new(NoSubjectTokens),
            None,
        )
    }

    pub(super) async fn login_token_endpoint(
        &self,
        login: &LoginApp,
    ) -> Result<url::Url, DelegationError> {
        self.login_endpoint
            .get_or_try_init(|| exchange::discover_token_endpoint(&self.login_http, &login.issuer))
            .await
            .cloned()
            .map_err(transient)
    }
}
