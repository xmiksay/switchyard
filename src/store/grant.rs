//! `grants` façade: an IdP refresh token held for a user (identity §2, §4), sealed with the
//! [`SecretBackend`] under AAD `grants\0refresh_token\0<id>`.
//!
//! Refreshing goes through [`GrantStore::lock`], which holds the row `FOR UPDATE` for the whole
//! refresh. An IdP that rotates refresh tokens and detects reuse would revoke the whole token
//! family if two requests refreshed concurrently, so the second one must wait, then see the
//! first one's result ([`GrantLock::access_expires_at`] in the future) and skip.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, DatabaseTransaction, EntityTrait,
    QueryFilter, QueryOrder, QuerySelect, Set, TransactionTrait,
};
use uuid::Uuid;

use crate::entity::grants;
use crate::secret::{Aad, Sealed, Secret, SecretBackend};

use super::{StoreError, db_err};

fn aad(id: Uuid) -> Aad<'static> {
    Aad {
        table: "grants",
        column: "refresh_token",
        row_id: id,
    }
}

pub struct NewGrant {
    pub user_id: Uuid,
    /// `session`, `mcp` (2b) or `trigger` (Fáze 3: one per user, for their personal triggers).
    pub kind: &'static str,
    /// Exactly for an `mcp` grant: the OAuth client it was consented to.
    pub oauth_client_id: Option<Uuid>,
    pub refresh_token: Secret,
    pub access_expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrantRecord {
    pub id: Uuid,
    pub user_id: Uuid,
    pub kind: String,
    pub oauth_client_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub access_expires_at: DateTime<Utc>,
    pub last_refreshed_at: Option<DateTime<Utc>>,
}

#[derive(Clone)]
pub struct GrantStore {
    db: DatabaseConnection,
    secrets: Arc<dyn SecretBackend>,
}

impl GrantStore {
    pub fn new(db: DatabaseConnection, secrets: Arc<dyn SecretBackend>) -> Self {
        Self { db, secrets }
    }

    pub async fn create(&self, new: NewGrant) -> Result<Uuid, StoreError> {
        let id = Uuid::new_v4();
        grants::ActiveModel {
            id: Set(id),
            user_id: Set(new.user_id),
            kind: Set(new.kind.to_owned()),
            oauth_client_id: Set(new.oauth_client_id),
            refresh_token: Set(seal(self.secrets.as_ref(), id, &new.refresh_token).await?),
            access_expires_at: Set(new.access_expires_at.into()),
            ..Default::default()
        }
        .insert(&self.db)
        .await
        .map_err(db_err("grant::create"))?;
        Ok(id)
    }

    pub async fn get(&self, id: Uuid) -> Result<Option<GrantRecord>, StoreError> {
        let row = grants::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(db_err("grant::get"))?;
        Ok(row.map(to_record))
    }

    /// The user's live MCP grant for `client_id`, if any — a remembered consent reuses it (T7).
    pub async fn find_mcp(
        &self,
        user_id: Uuid,
        client_id: Uuid,
    ) -> Result<Option<Uuid>, StoreError> {
        Ok(grants::Entity::find()
            .filter(grants::Column::UserId.eq(user_id))
            .filter(grants::Column::OauthClientId.eq(client_id))
            .filter(grants::Column::Kind.eq("mcp"))
            .one(&self.db)
            .await
            .map_err(db_err("grant::find_mcp"))?
            .map(|r| r.id))
    }

    /// The user's trigger grant (Fáze 3), if they allowed their triggers to act as them.
    pub async fn trigger_of(&self, user_id: Uuid) -> Result<Option<GrantRecord>, StoreError> {
        Ok(grants::Entity::find()
            .filter(grants::Column::UserId.eq(user_id))
            .filter(grants::Column::Kind.eq("trigger"))
            .one(&self.db)
            .await
            .map_err(db_err("grant::trigger_of"))?
            .map(to_record))
    }

    /// The user's grants of `kind`, newest first (`GET /api/grants`).
    pub async fn list_for_user(
        &self,
        user_id: Uuid,
        kind: &str,
    ) -> Result<Vec<GrantRecord>, StoreError> {
        Ok(grants::Entity::find()
            .filter(grants::Column::UserId.eq(user_id))
            .filter(grants::Column::Kind.eq(kind))
            .order_by_desc(grants::Column::CreatedAt)
            .all(&self.db)
            .await
            .map_err(db_err("grant::list_for_user"))?
            .into_iter()
            .map(to_record)
            .collect())
    }

    /// Deleting a grant ends every session bound to it (`ON DELETE CASCADE`).
    pub async fn delete(&self, id: Uuid) -> Result<(), StoreError> {
        grants::Entity::delete_by_id(id)
            .exec(&self.db)
            .await
            .map_err(db_err("grant::delete"))?;
        Ok(())
    }

    pub async fn delete_for_user(&self, user_id: Uuid) -> Result<u64, StoreError> {
        let res = grants::Entity::delete_many()
            .filter(grants::Column::UserId.eq(user_id))
            .exec(&self.db)
            .await
            .map_err(db_err("grant::delete_for_user"))?;
        Ok(res.rows_affected)
    }

    /// Locks the grant row for a refresh. `None` when the grant is gone (logged out, disabled,
    /// or a concurrent refresh hit `invalid_grant`).
    pub async fn lock(&self, id: Uuid) -> Result<Option<GrantLock>, StoreError> {
        let txn = self.db.begin().await.map_err(db_err("grant::lock"))?;
        let Some(row) = grants::Entity::find_by_id(id)
            .lock_exclusive()
            .one(&txn)
            .await
            .map_err(db_err("grant::lock"))?
        else {
            return Ok(None);
        };
        let sealed: Sealed = serde_json::from_value(row.refresh_token.clone())
            .map_err(|e| StoreError::Malformed(format!("grants.refresh_token: {e}")))?;
        let refresh_token = self
            .secrets
            .open(&aad(id), &sealed)
            .await
            .map_err(|e| StoreError::Malformed(format!("grants.refresh_token: {e}")))?;
        Ok(Some(GrantLock {
            txn,
            secrets: self.secrets.clone(),
            record: to_record(row),
            refresh_token,
        }))
    }
}

/// A grant row held `FOR UPDATE`. Dropping it without [`Self::rotate`] or [`Self::delete`]
/// rolls the transaction back and releases the lock.
pub struct GrantLock {
    txn: DatabaseTransaction,
    secrets: Arc<dyn SecretBackend>,
    pub record: GrantRecord,
    refresh_token: Secret,
}

impl GrantLock {
    pub fn refresh_token(&self) -> &Secret {
        &self.refresh_token
    }

    /// Stores the refreshed state and commits. `new_refresh_token` is `None` when the IdP did
    /// not rotate it (the old one stays valid).
    pub async fn rotate(
        self,
        new_refresh_token: Option<Secret>,
        access_expires_at: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let id = self.record.id;
        let mut active = grants::ActiveModel {
            id: Set(id),
            access_expires_at: Set(access_expires_at.into()),
            last_refreshed_at: Set(Some(Utc::now().into())),
            ..Default::default()
        };
        if let Some(token) = new_refresh_token {
            active.refresh_token = Set(seal(self.secrets.as_ref(), id, &token).await?);
        }
        active
            .update(&self.txn)
            .await
            .map_err(db_err("grant::rotate"))?;
        self.txn.commit().await.map_err(db_err("grant::rotate"))
    }

    /// Pushes the next refresh attempt to `until` after a transient failure and commits.
    pub async fn defer(self, until: DateTime<Utc>) -> Result<(), StoreError> {
        grants::ActiveModel {
            id: Set(self.record.id),
            access_expires_at: Set(until.into()),
            ..Default::default()
        }
        .update(&self.txn)
        .await
        .map_err(db_err("grant::defer"))?;
        self.txn.commit().await.map_err(db_err("grant::defer"))
    }

    /// Deletes the grant (and its sessions) and commits — the IdP said `invalid_grant`.
    pub async fn delete(self) -> Result<(), StoreError> {
        grants::Entity::delete_by_id(self.record.id)
            .exec(&self.txn)
            .await
            .map_err(db_err("grant::delete_locked"))?;
        self.txn
            .commit()
            .await
            .map_err(db_err("grant::delete_locked"))
    }
}

async fn seal(
    secrets: &dyn SecretBackend,
    id: Uuid,
    token: &Secret,
) -> Result<serde_json::Value, StoreError> {
    let sealed = secrets
        .seal(&aad(id), token)
        .await
        .map_err(|e| StoreError::Internal(format!("sealing a refresh token: {e}")))?;
    serde_json::to_value(sealed)
        .map_err(|e| StoreError::Internal(format!("encoding a sealed refresh token: {e}")))
}

fn to_record(row: grants::Model) -> GrantRecord {
    GrantRecord {
        id: row.id,
        user_id: row.user_id,
        kind: row.kind,
        oauth_client_id: row.oauth_client_id,
        created_at: row.created_at.with_timezone(&Utc),
        access_expires_at: row.access_expires_at.with_timezone(&Utc),
        last_refreshed_at: row.last_refreshed_at.map(|t| t.with_timezone(&Utc)),
    }
}
