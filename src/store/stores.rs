//! [`Stores`]: every aggregate's façade behind one on-demand handle.

use std::sync::Arc;

use sea_orm::{DatabaseConnection, DatabaseTransaction};

use crate::secret::{Keyring, SecretBackend};

use super::*;

/// Bundles every aggregate's façade behind one on-demand handle, built from a live
/// connection the same way `AppState::stores()` will in `server/state.rs` (owned by
/// another chunk).
///
/// Generic over the connection only for the definition stores: approving a change set writes
/// them all through one transaction ([`Stores::in_txn`]).
#[derive(Clone)]
pub struct Stores<C = DatabaseConnection> {
    db: C,
    secrets: Arc<dyn SecretBackend>,
    w: Writes,
}

impl Stores {
    /// `secrets` seals and opens every secret column (`sealed::SEALED_COLUMNS`).
    pub fn new(db: DatabaseConnection, secrets: Arc<dyn SecretBackend>) -> Self {
        Self {
            db,
            secrets,
            w: Writes::default(),
        }
    }

    pub fn db(&self) -> &DatabaseConnection {
        &self.db
    }

    /// Stores with the public test keyring — for tests only.
    #[doc(hidden)]
    pub fn for_tests(db: DatabaseConnection) -> Self {
        Self::new(db, Arc::new(Keyring::for_tests()))
    }

    pub fn sealed(&self) -> SealedStore {
        SealedStore::new(self.db.clone(), self.secrets.clone())
    }

    pub fn state(&self) -> StateStore {
        StateStore::new(self.db.clone())
    }

    pub fn memory(&self) -> MemoryStore {
        MemoryStore::new(self.db.clone())
    }

    pub fn run(&self) -> RunStore {
        RunStore::new(self.db.clone())
    }

    pub fn agent_session(&self) -> super::AgentSessionStore {
        super::AgentSessionStore::new(self.db.clone())
    }

    pub fn user(&self) -> UserStore {
        UserStore::new(self.db.clone())
    }

    pub fn runner(&self) -> super::RunnerStore {
        super::RunnerStore::new(self.db.clone())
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

    pub fn var(&self) -> VarStore {
        VarStore::new(self.db.clone(), self.secrets.clone())
    }

    pub fn session(&self) -> SessionStore {
        SessionStore::new(self.db.clone())
    }

    pub fn meta(&self) -> MetaStore {
        MetaStore::new(self.db.clone())
    }

    pub fn delivery(&self) -> DeliveryStore {
        DeliveryStore::new(self.db.clone())
    }

    pub fn error_events(&self) -> super::ErrorEventStore {
        super::ErrorEventStore::new(self.db.clone())
    }
}

impl<C: Conn> Stores<C> {
    /// The same stores over an open transaction.
    pub fn in_txn<'a>(&self, txn: &'a DatabaseTransaction) -> Stores<TxConn<'a>> {
        Stores {
            db: TxConn(txn),
            secrets: self.secrets.clone(),
            w: self.w,
        }
    }

    /// A transaction on this connection — a savepoint when it is one already.
    pub(crate) async fn begin(&self) -> Result<DatabaseTransaction, sea_orm::DbErr> {
        self.db.begin().await
    }

    /// The same stores with their writes stamped by `w`.
    pub(crate) fn with_writes(&self, w: Writes) -> Self {
        Self {
            db: self.db.clone(),
            secrets: self.secrets.clone(),
            w,
        }
    }

    pub fn secrets(&self) -> &Arc<dyn SecretBackend> {
        &self.secrets
    }

    pub fn service(&self) -> ServiceStore<C> {
        ServiceStore::new(self.db.clone()).with_writes(self.w)
    }

    pub fn external_app(&self) -> ExternalAppStore<C> {
        ExternalAppStore::new(self.db.clone(), self.secrets.clone()).with_writes(self.w)
    }

    pub fn authorization(&self) -> AuthorizationStore<C> {
        AuthorizationStore::new(self.db.clone(), self.secrets.clone()).with_writes(self.w)
    }

    pub fn instance(&self) -> InstanceStore<C> {
        InstanceStore::new(self.db.clone(), self.authorization()).with_writes(self.w)
    }

    pub fn api_call(&self) -> ApiCallStore<C> {
        ApiCallStore::new(self.db.clone()).with_writes(self.w)
    }

    pub fn script(&self) -> ScriptStore<C> {
        ScriptStore::new(self.db.clone(), self.instance()).with_writes(self.w)
    }

    pub fn command(&self) -> CommandStore<C> {
        CommandStore::new(self.db.clone(), self.instance()).with_writes(self.w)
    }

    pub fn tag(&self) -> TagStore<C> {
        TagStore::new(self.db.clone())
    }

    pub fn version(&self) -> VersionStore<C> {
        VersionStore::new(self.db.clone(), self.secrets.clone())
    }

    /// Triggers are not versioned; generic only so an approval re-checks them in its own
    /// transaction.
    pub fn hook(&self) -> HookStore<C> {
        HookStore::new(self.db.clone(), self.secrets.clone())
    }

    /// Plugins are not versioned; generic so an install and an approval run in one transaction.
    pub fn plugin(&self) -> PluginStore<C> {
        PluginStore::new(self.db.clone())
    }

    pub fn schedule(&self) -> ScheduleStore<C> {
        ScheduleStore::new(self.db.clone())
    }

    pub fn endpoint(&self) -> EndpointStore<C> {
        EndpointStore::new(self.db.clone(), self.instance()).with_writes(self.w)
    }

    pub fn skill(&self) -> SkillStore<C> {
        SkillStore::new(self.db.clone()).with_writes(self.w)
    }

    pub fn agent(&self) -> AgentStore<C> {
        AgentStore::new(
            self.db.clone(),
            self.skill(),
            self.endpoint(),
            self.instance(),
        )
        .with_writes(self.w)
    }
}
