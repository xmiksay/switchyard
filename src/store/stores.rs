//! [`Stores`]: every aggregate's façade behind one on-demand handle.

use std::sync::Arc;

use sea_orm::DatabaseConnection;

use crate::secret::{Keyring, SecretBackend};

use super::*;

/// Bundles every aggregate's façade behind one on-demand handle, built from a live
/// connection the same way `AppState::stores()` will in `server/state.rs` (owned by
/// another chunk).
#[derive(Clone)]
pub struct Stores {
    db: DatabaseConnection,
    secrets: Arc<dyn SecretBackend>,
}

impl Stores {
    /// `secrets` seals and opens every secret column (`sealed::SEALED_COLUMNS`).
    pub fn new(db: DatabaseConnection, secrets: Arc<dyn SecretBackend>) -> Self {
        Self { db, secrets }
    }

    /// Stores with the public test keyring — for tests only.
    #[doc(hidden)]
    pub fn for_tests(db: DatabaseConnection) -> Self {
        Self::new(db, Arc::new(Keyring::for_tests()))
    }

    pub fn secrets(&self) -> &Arc<dyn SecretBackend> {
        &self.secrets
    }

    pub fn service(&self) -> ServiceStore {
        ServiceStore::new(self.db.clone())
    }

    pub fn external_app(&self) -> ExternalAppStore {
        ExternalAppStore::new(self.db.clone(), self.secrets.clone())
    }

    pub fn authorization(&self) -> AuthorizationStore {
        AuthorizationStore::new(self.db.clone(), self.secrets.clone())
    }

    pub fn instance(&self) -> InstanceStore {
        InstanceStore::new(self.db.clone(), self.authorization())
    }

    pub fn sealed(&self) -> SealedStore {
        SealedStore::new(self.db.clone(), self.secrets.clone())
    }

    pub fn api_call(&self) -> ApiCallStore {
        ApiCallStore::new(self.db.clone())
    }

    pub fn script(&self) -> ScriptStore {
        ScriptStore::new(self.db.clone(), self.instance())
    }

    pub fn state(&self) -> StateStore {
        StateStore::new(self.db.clone())
    }

    pub fn tag(&self) -> TagStore {
        TagStore::new(self.db.clone())
    }

    pub fn endpoint(&self) -> EndpointStore {
        EndpointStore::new(self.db.clone(), self.instance())
    }

    pub fn run(&self) -> RunStore {
        RunStore::new(self.db.clone())
    }

    pub fn user(&self) -> UserStore {
        UserStore::new(self.db.clone())
    }

    pub fn service_token(&self) -> ServiceTokenStore {
        ServiceTokenStore::new(self.db.clone())
    }

    pub fn oauth(&self) -> OauthStore {
        OauthStore::new(self.db.clone())
    }

    pub fn grant(&self) -> GrantStore {
        GrantStore::new(self.db.clone(), self.secrets.clone())
    }

    pub fn session(&self) -> SessionStore {
        SessionStore::new(self.db.clone())
    }

    pub fn meta(&self) -> MetaStore {
        MetaStore::new(self.db.clone())
    }
}
