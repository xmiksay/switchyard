//! The connection the definition stores run over, and how their writes are stamped.
//!
//! The definition stores (`services` … `endpoints`) are generic over [`Conn`] so the approval of
//! a change set can write every object through the very same store code inside **one**
//! transaction ([`TxConn`]), and so a draft can be materialized into a transaction that is then
//! rolled back (roadmap 2c, R2c/T1). Everything else keeps using a plain `DatabaseConnection`.

use std::future::Future;
use std::pin::Pin;

use super::StoreError;
use super::meta::MetaStore;
use uuid::Uuid;

use crate::model::Scope;

use sea_orm::{
    AccessMode, ConnectionTrait, DatabaseTransaction, DbBackend, DbErr, ExecResult, IsolationLevel,
    QueryResult, Statement, TransactionError, TransactionTrait,
};

/// What a definition store can run over: a pooled connection or an open transaction.
pub trait Conn: ConnectionTrait + TransactionTrait + Clone + Send + Sync {}
impl<T: ConnectionTrait + TransactionTrait + Clone + Send + Sync> Conn for T {}

/// A borrowed open transaction as a [`Conn`]. A store's own `begin()` on it is a savepoint.
#[derive(Clone, Copy)]
pub struct TxConn<'a>(pub &'a DatabaseTransaction);

#[async_trait::async_trait]
impl ConnectionTrait for TxConn<'_> {
    fn get_database_backend(&self) -> DbBackend {
        self.0.get_database_backend()
    }

    async fn execute(&self, stmt: Statement) -> Result<ExecResult, DbErr> {
        self.0.execute(stmt).await
    }

    async fn execute_unprepared(&self, sql: &str) -> Result<ExecResult, DbErr> {
        self.0.execute_unprepared(sql).await
    }

    async fn query_one(&self, stmt: Statement) -> Result<Option<QueryResult>, DbErr> {
        self.0.query_one(stmt).await
    }

    async fn query_all(&self, stmt: Statement) -> Result<Vec<QueryResult>, DbErr> {
        self.0.query_all(stmt).await
    }
}

#[async_trait::async_trait]
impl TransactionTrait for TxConn<'_> {
    async fn begin(&self) -> Result<DatabaseTransaction, DbErr> {
        self.0.begin().await
    }

    async fn begin_with_config(
        &self,
        isolation_level: Option<IsolationLevel>,
        access_mode: Option<AccessMode>,
    ) -> Result<DatabaseTransaction, DbErr> {
        self.0.begin_with_config(isolation_level, access_mode).await
    }

    async fn transaction<F, T, E>(&self, callback: F) -> Result<T, TransactionError<E>>
    where
        F: for<'c> FnOnce(
                &'c DatabaseTransaction,
            ) -> Pin<Box<dyn Future<Output = Result<T, E>> + Send + 'c>>
            + Send,
        T: Send,
        E: std::fmt::Display + std::fmt::Debug + Send,
    {
        self.0.transaction(callback).await
    }

    async fn transaction_with_config<F, T, E>(
        &self,
        callback: F,
        isolation_level: Option<IsolationLevel>,
        access_mode: Option<AccessMode>,
    ) -> Result<T, TransactionError<E>>
    where
        F: for<'c> FnOnce(
                &'c DatabaseTransaction,
            ) -> Pin<Box<dyn Future<Output = Result<T, E>> + Send + 'c>>
            + Send,
        T: Send,
        E: std::fmt::Display + std::fmt::Debug + Send,
    {
        self.0
            .transaction_with_config(callback, isolation_level, access_mode)
            .await
    }
}

/// How a definition store's writes are stamped.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Writes {
    /// The approved version a space row is materialized from (`version_id`). A space row
    /// without one is refused: only approving a change set writes the space (roadmap 2c).
    pub(crate) stamp: Option<Uuid>,
    /// The caller bumps `definitions_generation` once for the whole batch (an approval).
    pub(crate) deferred_bump: bool,
}

impl Writes {
    /// Bumps the generation for a write in `scope`: a personal one leaves the space's alone.
    pub(crate) async fn bump<C: ConnectionTrait>(
        &self,
        conn: &C,
        scope: Scope,
    ) -> Result<(), StoreError> {
        if self.deferred_bump {
            return Ok(());
        }
        match scope {
            Scope::Space => MetaStore::bump_generation_in(conn).await?,
            Scope::User(_) => MetaStore::bump_personal_generation_in(conn).await?,
        };
        Ok(())
    }

    /// The `version_id` column of a row in `scope`.
    pub(crate) fn version_id(&self, scope: Scope) -> Result<Option<Uuid>, StoreError> {
        match scope {
            Scope::User(_) => Ok(None),
            Scope::Space => self.stamp.map(Some).ok_or_else(|| {
                StoreError::Conflict(
                    "a space definition changes only by approving a change set".into(),
                )
            }),
        }
    }
}
