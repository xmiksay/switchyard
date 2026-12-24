//! Browser login sessions.
//!
//! A session token is a bearer credential exactly like a service token, so it is stored the
//! same way: sha256 of the plaintext as the primary key, never the plaintext itself. A stolen
//! database dump therefore yields no usable session.

use chrono::{DateTime, Utc};
use sea_orm::{ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, Set};
use uuid::Uuid;

use crate::entity::{sessions, users};

use super::{StoreError, db_err, sha256_hex};

/// The user behind a resolved session, and the IdP grant it refreshes from (`None` for a
/// password login). What the user may do is decided later, by `server::principal::load_principal`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionUser {
    pub user_id: Uuid,
    pub grant_id: Option<Uuid>,
}

#[derive(Clone)]
pub struct SessionStore {
    db: DatabaseConnection,
}

impl SessionStore {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// Stores a session for `user_id`, keyed by the hash of `plaintext`.
    pub async fn create(
        &self,
        plaintext: &str,
        user_id: Uuid,
        grant_id: Option<Uuid>,
        expires_at: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        sessions::ActiveModel {
            token_hash: Set(sha256_hex(plaintext.as_bytes())),
            user_id: Set(user_id),
            grant_id: Set(grant_id),
            expires_at: Set(expires_at.into()),
            ..Default::default()
        }
        .insert(&self.db)
        .await
        .map_err(db_err("session::create"))?;
        Ok(())
    }

    /// Resolves a caller-presented cookie value. `Ok(None)` covers "no such session",
    /// "expired" and "the user has since been deleted" alike: a caller must not be able to
    /// tell those apart, for the same reason `ServiceTokenStore::resolve` does not.
    pub async fn resolve(&self, plaintext: &str) -> Result<Option<SessionUser>, StoreError> {
        let hash = sha256_hex(plaintext.as_bytes());
        let Some(row) = sessions::Entity::find_by_id(hash)
            .one(&self.db)
            .await
            .map_err(db_err("session::resolve"))?
        else {
            return Ok(None);
        };
        if row.expires_at.with_timezone(&Utc) <= Utc::now() {
            return Ok(None);
        }
        let Some(user) = users::Entity::find_by_id(row.user_id)
            .one(&self.db)
            .await
            .map_err(db_err("session::resolve_user"))?
        else {
            return Ok(None);
        };
        Ok(Some(SessionUser {
            user_id: user.id,
            grant_id: row.grant_id,
        }))
    }

    /// Logout. Deleting a session that is already gone is not an error — logout is idempotent,
    /// and a caller retrying it must not see a failure.
    pub async fn delete(&self, plaintext: &str) -> Result<(), StoreError> {
        sessions::Entity::delete_by_id(sha256_hex(plaintext.as_bytes()))
            .exec(&self.db)
            .await
            .map_err(db_err("session::delete"))?;
        Ok(())
    }

    /// The grant behind a session, so logout can delete both.
    pub async fn grant_of(&self, plaintext: &str) -> Result<Option<Uuid>, StoreError> {
        let row = sessions::Entity::find_by_id(sha256_hex(plaintext.as_bytes()))
            .one(&self.db)
            .await
            .map_err(db_err("session::grant_of"))?;
        Ok(row.and_then(|r| r.grant_id))
    }

    /// `user disable`: every session of the user ends at once.
    pub async fn delete_for_user(&self, user_id: Uuid) -> Result<u64, StoreError> {
        let res = sessions::Entity::delete_many()
            .filter(sessions::Column::UserId.eq(user_id))
            .exec(&self.db)
            .await
            .map_err(db_err("session::delete_for_user"))?;
        Ok(res.rows_affected)
    }

    /// Drops every session whose expiry has passed. Called by `server::retention`'s background
    /// sweep; sessions are otherwise only removed on logout, so without this the table grows
    /// without bound.
    pub async fn purge_expired(&self) -> Result<u64, StoreError> {
        let res = sessions::Entity::delete_many()
            .filter(sessions::Column::ExpiresAt.lt(Utc::now()))
            .exec(&self.db)
            .await
            .map_err(db_err("session::purge_expired"))?;
        Ok(res.rows_affected)
    }
}
