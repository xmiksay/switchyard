//! Browser login sessions.
//!
//! A session token is a bearer credential exactly like a service token, so it is stored the
//! same way: sha256 of the plaintext as the primary key, never the plaintext itself. A stolen
//! database dump therefore yields no usable session.

use chrono::{DateTime, Utc};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait,
    QueryFilter, Set, Statement, TransactionTrait,
};
use uuid::Uuid;

use crate::entity::{sessions, users};

use super::{ABSOLUTE_FAMILY_TTL_DAYS, StoreError, db_err, sha256_hex, stmt};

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

    /// Drops every session whose expiry has passed, together with the grant it refreshed from.
    /// Called by `server::retention`'s background sweep; sessions are otherwise only removed on
    /// logout, so without this the table grows without bound — and the `ON DELETE CASCADE` runs
    /// only grant → session, so an expired session's sealed offline refresh token would
    /// otherwise outlive it forever (identity §8: keep those to a minimum).
    pub async fn purge_expired(&self) -> Result<u64, StoreError> {
        let txn = self
            .db
            .begin()
            .await
            .map_err(db_err("session::purge_expired"))?;
        // Deleting the grants first cascades their sessions away.
        let via_grants = txn
            .execute(Statement::from_string(
                DbBackend::Postgres,
                "DELETE FROM grants WHERE id IN \
                 (SELECT grant_id FROM sessions WHERE grant_id IS NOT NULL AND expires_at < now())",
            ))
            .await
            .map_err(db_err("session::purge_expired_grants"))?;
        let direct = sessions::Entity::delete_many()
            .filter(sessions::Column::ExpiresAt.lt(Utc::now()))
            .exec(&txn)
            .await
            .map_err(db_err("session::purge_expired"))?;
        txn.commit()
            .await
            .map_err(db_err("session::purge_expired"))?;
        // A grant backs exactly one session, so each deleted grant is one deleted session.
        Ok(via_grants.rows_affected() + direct.rows_affected)
    }

    /// Retention (R2b/O5): an MCP grant none of whose OAuth tokens has been usable for more than
    /// an hour serves nobody — each revoked, or its access token expired and its refresh token
    /// expired or its family past [`ABSOLUTE_FAMILY_TTL_DAYS`] (a family the client stopped
    /// refreshing ends there even while its last refresh row would still be in date). Returns the
    /// ids deleted (the caller purges their cached tokens).
    pub async fn purge_idle_mcp(&self) -> Result<Vec<Uuid>, StoreError> {
        let rows = self
            .db
            .query_all(stmt(
                "DELETE FROM grants g WHERE g.kind = 'mcp' \
                 AND g.created_at < now() - interval '1 hour' \
                 AND NOT EXISTS (SELECT 1 FROM oauth_tokens t WHERE t.grant_id = g.id \
                     AND NOT t.revoked AND (t.access_expires_at > now() - interval '1 hour' \
                         OR (t.refresh_expires_at > now() - interval '1 hour' \
                             AND (SELECT min(f.created_at) FROM oauth_tokens f \
                                  WHERE f.family_id = t.family_id) \
                                 > now() - interval '1 hour' - make_interval(days => $1)))) \
                 RETURNING g.id",
                vec![ABSOLUTE_FAMILY_TTL_DAYS.into()],
            ))
            .await
            .map_err(db_err("grant::purge_idle_mcp"))?;
        rows.into_iter()
            .map(|r| {
                r.try_get::<Uuid>("", "id")
                    .map_err(db_err("grant::purge_idle_mcp"))
            })
            .collect()
    }

    /// Deletes `session` grants no session references any more (e.g. the session insert after
    /// an OIDC login failed). Only grants older than [`ORPHAN_GRACE`] go: a login creates the
    /// grant a moment before its session, and the sweep must not delete it in between.
    pub async fn purge_orphaned_grants(&self) -> Result<u64, StoreError> {
        let res = self
            .db
            .execute(Statement::from_string(
                DbBackend::Postgres,
                format!(
                    "DELETE FROM grants g WHERE g.kind = 'session' \
                     AND g.created_at < now() - interval '{} seconds' \
                     AND NOT EXISTS (SELECT 1 FROM sessions s WHERE s.grant_id = g.id)",
                    ORPHAN_GRACE.as_secs()
                ),
            ))
            .await
            .map_err(db_err("session::purge_orphaned_grants"))?;
        Ok(res.rows_affected())
    }
}

/// How old an unreferenced `session` grant must be before the sweep treats it as orphaned.
const ORPHAN_GRACE: std::time::Duration = std::time::Duration::from_secs(60 * 60);
