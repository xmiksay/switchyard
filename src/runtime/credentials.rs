//! Turns a planned instance's authorization into the header its requests carry (identity §3):
//! the stored token, a client-credentials token of the app, or a delegated token minted from the
//! caller's own login-IdP token (OBO / token exchange). Minting happens once per call, *before*
//! `http::send`, so a redirect hop never mints again; `send` only re-checks the origin on every
//! hop and attaches the ready header (I5).
//!
//! No fallback: a delegated instance without a user assertion fails `no_user_assertion`, never
//! quietly uses an application identity.

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::Utc;
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, OnceCell};
use uuid::Uuid;

use crate::credential::{
    ClientCredentials, Delegation, DelegationError, ExchangeError, SourceKey, TokenGrant, TokenKey,
    exchange,
};
use crate::http::{AppliedAuth, Placement};

pub use super::minter::{LoginApp, Minter, NoSubjectTokens};
use crate::model::{
    AuthorizationStatus, ClientAuth, CredentialPlacement, DelegatedFlow, LOGIN_APP,
};
use crate::resolve::plan::{PlannedAuth, PlannedInstance};
use crate::secret::Secret;
use crate::store::{StoredAuthorization, Stores};

pub(super) fn transient(e: ExchangeError) -> DelegationError {
    DelegationError::Transient {
        message: e.to_string(),
    }
}

/// Maps a token endpoint's refusal for a *delegated* exchange.
fn delegated_error(e: ExchangeError, app: &str, scope: &str) -> DelegationError {
    match e {
        // The caller's own assertion was refused: their delegation is over.
        ExchangeError::InvalidGrant => DelegationError::DelegationExpired,
        ExchangeError::InteractionRequired { claims } => {
            DelegationError::InteractionRequired { claims }
        }
        ExchangeError::ConsentRequired => DelegationError::ConsentRequired {
            app: app.to_owned(),
            scope: scope.to_owned(),
        },
        other => transient(other),
    }
}

/// One run's credential state: who the run delegates for and what it already loaded.
pub struct RunCredentials {
    minter: Arc<Minter>,
    stores: Option<Stores>,
    delegation: Delegation,
    live: OnceCell<Result<(), DelegationError>>,
    loaded: Mutex<BTreeMap<Uuid, StoredAuthorization>>,
}

impl RunCredentials {
    pub fn new(minter: Arc<Minter>, stores: Option<Stores>, delegation: Delegation) -> Self {
        Self {
            minter,
            stores,
            delegation,
            live: OnceCell::new(),
            loaded: Mutex::new(BTreeMap::new()),
        }
    }

    /// No store, no delegation: only `none` instances work (unit tests).
    pub fn unauthenticated() -> Self {
        Self::new(Arc::new(Minter::offline()), None, Delegation::None)
    }

    pub fn delegation(&self) -> &Delegation {
        &self.delegation
    }

    /// The authorization row `id`, loaded once per run, refused when expired or revoked.
    async fn authorization(&self, id: Uuid) -> Result<StoredAuthorization, DelegationError> {
        let mut loaded = self.loaded.lock().await;
        let stored = match loaded.get(&id) {
            Some(stored) => stored.clone(),
            None => {
                let stores = self
                    .stores
                    .as_ref()
                    .ok_or_else(|| DelegationError::Transient {
                        message: "no credential store in this run".into(),
                    })?;
                let stored = stores
                    .authorization()
                    .get_by_id(id)
                    .await
                    .map_err(|e| DelegationError::Transient {
                        message: e.to_string(),
                    })?
                    .ok_or_else(|| DelegationError::Transient {
                        message: "authorization no longer exists".into(),
                    })?;
                loaded.insert(id, stored.clone());
                stored
            }
        };
        let name = stored.authorization.slug.as_str().to_owned();
        match stored.authorization.status(Utc::now()) {
            AuthorizationStatus::Active => Ok(stored),
            AuthorizationStatus::Expired => Err(DelegationError::AuthorizationExpired {
                authorization: name,
            }),
            AuthorizationStatus::Revoked => Err(DelegationError::AuthorizationRevoked {
                authorization: name,
            }),
        }
    }

    /// The raw credential of `instance` for a setup step (a checkout's token, Fáze 7): a `token`
    /// authorization's stored value or an `app` authorization's minted access token. Anything
    /// else has no credential a process could be given — `resolve` already refused it; this is
    /// the backstop.
    pub async fn raw_for(&self, instance: &PlannedInstance) -> Result<Secret, DelegationError> {
        match &instance.auth {
            PlannedAuth::Token { id, .. } => {
                let stored = self.authorization(*id).await?;
                stored.authorization.credential.clone().ok_or_else(|| {
                    DelegationError::AuthorizationMissingCredential {
                        authorization: stored.authorization.slug.as_str().to_owned(),
                    }
                })
            }
            PlannedAuth::App {
                id, app, scopes, ..
            } => {
                let stored = self.authorization(*id).await?;
                self.app_token(*id, &stored, app.as_str(), scopes).await
            }
            PlannedAuth::None | PlannedAuth::Delegated { .. } => Err(DelegationError::Transient {
                message: format!(
                    "instance {:?} has no application credential for a process",
                    instance.slug.as_str()
                ),
            }),
        }
    }

    /// The header for a call through `instance`, `None` for a `none` authorization.
    pub async fn header_for(
        &self,
        instance: &PlannedInstance,
    ) -> Result<Option<AppliedAuth>, DelegationError> {
        let (stored, token) = match &instance.auth {
            PlannedAuth::None => return Ok(None),
            PlannedAuth::Token { id, .. } => {
                let stored = self.authorization(*id).await?;
                let token = stored.authorization.credential.clone().ok_or_else(|| {
                    DelegationError::AuthorizationMissingCredential {
                        authorization: stored.authorization.slug.as_str().to_owned(),
                    }
                })?;
                (stored, token)
            }
            PlannedAuth::App {
                id, app, scopes, ..
            } => {
                let stored = self.authorization(*id).await?;
                let token = self.app_token(*id, &stored, app.as_str(), scopes).await?;
                (stored, token)
            }
            PlannedAuth::Delegated {
                id,
                flow,
                scopes,
                audience,
                ..
            } => {
                let stored = self.authorization(*id).await?;
                let token = self
                    .delegated_token(*flow, scopes, audience.as_deref())
                    .await?;
                (stored, token)
            }
        };
        let auth = &stored.authorization;
        let transient = |e: crate::secret::CredError| DelegationError::Transient {
            message: e.to_string(),
        };
        if auth.placement == CredentialPlacement::PathPrefix {
            let prefix = token
                .into_path_prefix(&auth.value_template)
                .map_err(transient)?;
            return Ok(Some(AppliedAuth {
                bound_origin: instance.origin.clone(),
                placement: Placement::PathPrefix(prefix),
            }));
        }
        let name = ::http::HeaderName::try_from(auth.header_name.as_str()).map_err(|_| {
            DelegationError::Transient {
                message: format!("{:?} is not a valid header name", auth.header_name),
            }
        })?;
        let value = token
            .into_header_value(&auth.value_template)
            .map_err(transient)?;
        Ok(Some(AppliedAuth::header(
            instance.origin.clone(),
            name,
            value,
        )))
    }

    async fn app_token(
        &self,
        id: Uuid,
        stored: &StoredAuthorization,
        app: &str,
        scopes: &[String],
    ) -> Result<Secret, DelegationError> {
        let stores = self
            .stores
            .as_ref()
            .ok_or_else(|| DelegationError::Transient {
                message: "no credential store in this run".into(),
            })?;
        let app_id = stored.app_id.ok_or_else(|| DelegationError::Transient {
            message: "app authorization without an app".into(),
        })?;
        let scope = scopes.join(" ");
        let key = TokenKey {
            source: SourceKey::Authorization(id),
            subject: String::new(),
            app: app.to_owned(),
            scope: scope.clone(),
        };
        let minter = &self.minter;
        minter
            .cache
            .get_or_mint(key, || async {
                let ext = stores
                    .external_app()
                    .get_by_id(app_id)
                    .await
                    .map_err(|e| DelegationError::Transient {
                        message: e.to_string(),
                    })?
                    .ok_or_else(|| DelegationError::Transient {
                        message: "external app no longer exists".into(),
                    })?;
                let client = match ext.client_auth {
                    ClientAuth::Secret => ClientCredentials::Secret {
                        client_id: ext.client_id.clone(),
                        secret: ext.client_secret.clone().ok_or_else(|| {
                            DelegationError::Transient {
                                message: format!("external app {app:?} has no client secret"),
                            }
                        })?,
                    },
                    ClientAuth::Federated => ClientCredentials::Federated {
                        client_id: ext.client_id.clone(),
                        assertion_file: minter.federated_token_file.clone().ok_or_else(|| {
                            DelegationError::Transient {
                                message: "SY_FEDERATED_TOKEN_FILE is not set".into(),
                            }
                        })?,
                    },
                };
                let endpoint =
                    exchange::discover_token_endpoint(&minter.app_http, ext.issuer.as_str())
                        .await
                        .map_err(transient)?;
                minter
                    .app_exchanger
                    .exchange(
                        &endpoint,
                        &client,
                        &TokenGrant::ClientCredentials {
                            scope: scope.clone(),
                        },
                    )
                    .await
                    .map_err(transient)
            })
            .await
    }

    async fn delegated_token(
        &self,
        flow: DelegatedFlow,
        scopes: &[String],
        audience: Option<&str>,
    ) -> Result<Secret, DelegationError> {
        let (source, subject) = match &self.delegation {
            Delegation::None => return Err(DelegationError::NoUserAssertion),
            Delegation::Grant {
                grant_id, subject, ..
            } => (SourceKey::Grant(*grant_id), subject.clone()),
            Delegation::IdpToken {
                token_hash,
                subject,
                expires_at,
                ..
            } => {
                if *expires_at <= Utc::now() {
                    return Err(DelegationError::DelegationExpired);
                }
                (SourceKey::Raw(*token_hash), subject.clone())
            }
        };
        let login = self
            .minter
            .login
            .clone()
            .ok_or(DelegationError::LoginNotConfigured)?;
        // Identity §8: the delegation is checked before any cached token is handed out.
        self.live
            .get_or_init(|| async {
                match self.minter.subject_tokens.is_live(&self.delegation).await {
                    Ok(true) => Ok(()),
                    Ok(false) => Err(DelegationError::DelegationExpired),
                    Err(e) => Err(e),
                }
            })
            .await
            .clone()?;

        let scope = scopes.join(" ");
        let key = TokenKey {
            source,
            subject,
            app: LOGIN_APP.to_owned(),
            scope: format!("{}|{}|{}", flow.as_str(), audience.unwrap_or(""), scope),
        };
        let minter = &self.minter;
        let delegation = &self.delegation;
        minter
            .cache
            .get_or_mint(key, || async {
                let t0 = match delegation {
                    Delegation::IdpToken { token, .. } => token.clone(),
                    _ => minter.subject_tokens.subject_token(delegation).await?,
                };
                let endpoint = minter.login_token_endpoint(&login).await?;
                let client = ClientCredentials::Secret {
                    client_id: login.client_id.clone(),
                    secret: login.client_secret.clone(),
                };
                let grant = match flow {
                    DelegatedFlow::Obo => TokenGrant::Obo {
                        assertion: t0,
                        scope: scope.clone(),
                    },
                    DelegatedFlow::TokenExchange => TokenGrant::TokenExchange {
                        subject_token: t0,
                        audience: audience.map(str::to_owned),
                        scope: scope.clone(),
                    },
                };
                minter
                    .login_exchanger
                    .exchange(&endpoint, &client, &grant)
                    .await
                    .map_err(|e| delegated_error(e, LOGIN_APP, &scope))
            })
            .await
    }
}

/// The token hash a raw IdP token is cached under.
pub fn token_hash(raw: &str) -> [u8; 32] {
    Sha256::digest(raw.as_bytes()).into()
}

#[cfg(test)]
#[path = "credentials_tests.rs"]
mod tests;
