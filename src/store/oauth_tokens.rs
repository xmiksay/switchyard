//! `oauth_tokens` — hashed access/refresh pairs, split out of `oauth.rs` to keep both files
//! under the line cap; these methods extend [`super::oauth::OauthStore`] rather than define
//! a separate façade, since a token is never meaningful without its issuing client/consent.
//!
//! `family_id` implements RFC 9700 §6.1's rotation-and-reuse-detection recommendation:
//! [`OauthStore::rotate_refresh_token`] (in `oauth_redeem`, with the code redemption) revokes
//! the presented row and issues a fresh pair in the same family; if the *same*
//! (already-revoked) refresh token is ever presented again — proof someone is replaying a
//! stolen token — [`OauthStore::revoke_family`] kills every token descended from that
//! authorization, not just the one being reused.

use std::time::Duration;

use chrono::Utc;
use sea_orm::sea_query::Expr;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseTransaction, EntityTrait, QueryFilter,
    QueryOrder, Set,
};
use uuid::Uuid;

use super::oauth::OauthStore;
use super::oauth_redeem::begin_read_committed;
use super::service_token::generate_plaintext;
use super::state_sql::stmt;
use super::{StoreError, db_err, sha256_hex};

/// Advisory lock class of a token family (`lock_family`).
const FAMILY_LOCK_CLASS: i32 = 0x5359_4F46; // "SYOF"
use crate::entity::oauth_tokens;

/// A freshly issued (or rotated) pair. Both token strings exist only here — they are never
/// stored, only their sha256 hashes are. Plain `String`s because the token response (and the
/// tests that call with them) must read them; its `Debug` is hand-written to redact both (#61).
#[derive(Clone)]
pub struct IssuedOauthToken {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub family_id: Uuid,
}

impl std::fmt::Debug for IssuedOauthToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Destructured so a new field fails to compile here until it is printed or redacted.
        let Self {
            access_token: _,
            refresh_token,
            family_id,
        } = self;
        f.debug_struct("IssuedOauthToken")
            .field("access_token", &"<redacted>")
            .field(
                "refresh_token",
                &refresh_token.as_ref().map(|_| "<redacted>"),
            )
            .field("family_id", family_id)
            .finish()
    }
}

/// Bundles a token's identity fields — kept separate from the TTLs and the `family_id` that
/// vary by call site, so [`OauthStore::issue_token`]/`insert_token` stay under clippy's
/// argument-count limit.
#[derive(Debug, Clone)]
pub struct TokenGrant {
    pub client_id: Uuid,
    pub user_id: Uuid,
    /// The MCP grant this token delegates through (2b), if any.
    pub grant_id: Option<Uuid>,
    pub scope: Option<String>,
    pub resource: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OauthToken {
    pub id: i64,
    pub client_id: Uuid,
    pub user_id: Uuid,
    pub grant_id: Option<Uuid>,
    pub family_id: Uuid,
    pub scope: Option<String>,
    pub resource: Option<String>,
    pub revoked: bool,
    pub access_expires_at: chrono::DateTime<Utc>,
    pub refresh_expires_at: Option<chrono::DateTime<Utc>>,
    pub created_at: chrono::DateTime<Utc>,
}

impl OauthStore {
    pub async fn issue_token(
        &self,
        grant: TokenGrant,
        access_ttl: Duration,
        refresh_ttl: Option<Duration>,
    ) -> Result<IssuedOauthToken, StoreError> {
        insert_token(&self.db, grant, Uuid::new_v4(), access_ttl, refresh_ttl).await
    }

    /// Revokes every token descended from `family_id` — the whole-family response to
    /// detected refresh-token reuse.
    pub async fn revoke_family(&self, family_id: Uuid) -> Result<(), StoreError> {
        let ctx = "oauth::revoke_family";
        let txn = begin_read_committed(&self.db, ctx).await?;
        lock_family(&txn, family_id).await?;
        revoke_family_in(&txn, family_id).await?;
        txn.commit().await.map_err(db_err(ctx))
    }

    /// `user disable`: every OAuth token of the user is deleted, so MCP clients must sign in
    /// again (and are refused while the account stays disabled). No family lock: `disable` sets
    /// `disabled_at` first, which waits for every redemption holding the user's row `FOR SHARE`
    /// (`oauth_redeem`'s lock order), so by the time this runs no new pair is in flight and none
    /// can start.
    pub async fn delete_all_for_user(&self, user_id: Uuid) -> Result<u64, StoreError> {
        let res = oauth_tokens::Entity::delete_many()
            .filter(oauth_tokens::Column::UserId.eq(user_id))
            .exec(&self.db)
            .await
            .map_err(db_err("oauth::delete_all_for_user"))?;
        Ok(res.rows_affected)
    }

    /// The `created_at` of the oldest row sharing `family_id` — the family's original
    /// issuance time. [`rotate_refresh_token`](Self::rotate_refresh_token) only ever carries
    /// each row's own TTL *duration* forward, never an absolute deadline, so an absolute
    /// family lifetime (`server::oauth::refresh`) has nothing else to check
    /// against. `None` only for an unknown `family_id` — never for one that has just rotated,
    /// since the row inserted by that rotation is itself a family member.
    pub async fn family_started_at(
        &self,
        family_id: Uuid,
    ) -> Result<Option<chrono::DateTime<Utc>>, StoreError> {
        let oldest = oauth_tokens::Entity::find()
            .filter(oauth_tokens::Column::FamilyId.eq(family_id))
            .order_by_asc(oauth_tokens::Column::CreatedAt)
            .one(&self.db)
            .await
            .map_err(db_err("oauth::family_started_at"))?;
        Ok(oldest.map(|r| r.created_at.with_timezone(&Utc)))
    }

    /// `Ok(None)` for "no such token", "revoked" and "expired" alike.
    pub async fn resolve_access_token(
        &self,
        access_token: &str,
    ) -> Result<Option<OauthToken>, StoreError> {
        let hash = sha256_hex(access_token.as_bytes());
        let Some(row) = oauth_tokens::Entity::find()
            .filter(oauth_tokens::Column::AccessTokenHash.eq(hash))
            .one(&self.db)
            .await
            .map_err(db_err("oauth::resolve_access_token"))?
        else {
            return Ok(None);
        };
        if row.revoked || row.access_expires_at.with_timezone(&Utc) <= Utc::now() {
            return Ok(None);
        }
        Ok(Some(to_model(row)))
    }
}

/// Inserts a fresh pair into `family_id` on `db` — the pool, or the transaction a redemption
/// burns its code or refresh token in (`oauth_redeem`).
pub(super) async fn insert_token<C: ConnectionTrait>(
    db: &C,
    grant: TokenGrant,
    family_id: Uuid,
    access_ttl: Duration,
    refresh_ttl: Option<Duration>,
) -> Result<IssuedOauthToken, StoreError> {
    let now = Utc::now();
    let access_expires_at = now
        + chrono::Duration::from_std(access_ttl).map_err(|e| {
            StoreError::Internal(format!("oauth_tokens: access_ttl out of range: {e}"))
        })?;
    let refresh_expires_at = refresh_ttl
        .map(|ttl| {
            chrono::Duration::from_std(ttl)
                .map(|d| now + d)
                .map_err(|e| {
                    StoreError::Internal(format!("oauth_tokens: refresh_ttl out of range: {e}"))
                })
        })
        .transpose()?;

    let access_token = generate_plaintext();
    let refresh_token = refresh_ttl.map(|_| generate_plaintext());

    oauth_tokens::ActiveModel {
        access_token_hash: Set(sha256_hex(access_token.as_bytes())),
        refresh_token_hash: Set(refresh_token.as_deref().map(|t| sha256_hex(t.as_bytes()))),
        client_id: Set(grant.client_id),
        user_id: Set(grant.user_id),
        grant_id: Set(grant.grant_id),
        family_id: Set(family_id),
        scope: Set(grant.scope),
        resource: Set(grant.resource),
        revoked: Set(false),
        access_expires_at: Set(access_expires_at.into()),
        refresh_expires_at: Set(refresh_expires_at.map(Into::into)),
        ..Default::default()
    }
    .insert(db)
    .await
    .map_err(db_err("oauth::insert_token"))?;

    Ok(IssuedOauthToken {
        access_token,
        refresh_token,
        family_id,
    })
}

/// Serialises everything that changes `family_id` until `txn` ends: a rotation (burn + insert of
/// the successor) and a revocation. Without it a revoking `UPDATE` under READ COMMITTED takes its
/// snapshot before a concurrent rotation's successor exists, waits on the burned row's lock, skips
/// it as revoked and never sees the successor — which stays live. Taken before any row lock or
/// conditional `UPDATE` on the family's tokens, so the lock order is always family, then rows.
pub(super) async fn lock_family(
    txn: &DatabaseTransaction,
    family_id: Uuid,
) -> Result<(), StoreError> {
    txn.execute(stmt(
        "SELECT pg_advisory_xact_lock($1, hashtext($2))",
        vec![FAMILY_LOCK_CLASS.into(), family_id.to_string().into()],
    ))
    .await
    .map_err(db_err("oauth::lock_family"))?;
    Ok(())
}

/// Revokes every token of `family_id` in one statement, inside a transaction that already holds
/// [`lock_family`].
pub(super) async fn revoke_family_in(
    txn: &DatabaseTransaction,
    family_id: Uuid,
) -> Result<(), StoreError> {
    oauth_tokens::Entity::update_many()
        .col_expr(oauth_tokens::Column::Revoked, Expr::value(true))
        .filter(oauth_tokens::Column::FamilyId.eq(family_id))
        .filter(oauth_tokens::Column::Revoked.eq(false))
        .exec(txn)
        .await
        .map_err(db_err("oauth::revoke_family"))?;
    Ok(())
}

fn to_model(row: oauth_tokens::Model) -> OauthToken {
    OauthToken {
        id: row.id,
        client_id: row.client_id,
        user_id: row.user_id,
        grant_id: row.grant_id,
        family_id: row.family_id,
        scope: row.scope,
        resource: row.resource,
        revoked: row.revoked,
        access_expires_at: row.access_expires_at.with_timezone(&Utc),
        refresh_expires_at: row.refresh_expires_at.map(|d| d.with_timezone(&Utc)),
        created_at: row.created_at.with_timezone(&Utc),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issued_token_debug_never_prints_either_token() {
        let issued = IssuedOauthToken {
            access_token: "access-plain".into(),
            refresh_token: Some("refresh-plain".into()),
            family_id: Uuid::nil(),
        };
        let rendered = format!("{issued:?}");
        assert!(!rendered.contains("access-plain"));
        assert!(!rendered.contains("refresh-plain"));
    }
}
