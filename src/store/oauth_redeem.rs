//! The two single-use redemptions of the OAuth AS (issue #73), split out of `oauth.rs` /
//! `oauth_tokens.rs` for the line cap: an authorization code ([`OauthStore::redeem_code`]) and
//! a refresh token ([`OauthStore::rotate_refresh_token`]).
//!
//! Both follow one shape so that exactly one of any number of concurrent redemptions wins: a
//! **conditional `UPDATE … RETURNING`** burns the row only while it is still unused, inside a
//! transaction that also inserts the new token pair. A racing redemption blocks on the row lock
//! until the winner commits, then sees the row burned (Postgres re-checks the `WHERE` on the
//! committed row) and takes the replay path — which, because the winner's pair was committed in
//! the same transaction as the burn, revokes that pair too.
//!
//! Every change to a token family — a rotation, a revocation — first takes the family's
//! advisory lock (`oauth_tokens::lock_family`), so a revocation never runs beside a rotation
//! whose successor its snapshot cannot see.

use std::time::Duration;

use chrono::Utc;
use sea_orm::sea_query::Expr;
use sea_orm::{
    ColumnTrait, Condition, DatabaseConnection, DatabaseTransaction, EntityTrait, IsolationLevel,
    QueryFilter, TransactionTrait,
};
use uuid::Uuid;

use crate::entity::{oauth_codes, oauth_tokens};
use crate::secret::Secret;

use super::oauth::{OauthCode, OauthStore, code_to_model};
use super::oauth_tokens::{
    IssuedOauthToken, TokenGrant, insert_token, lock_family, revoke_family_in,
};
use super::{StoreError, db_err, sha256_hex};

/// What [`OauthStore::redeem_code`] made of a presented code.
#[derive(Debug)]
pub enum CodeRedemption<E> {
    /// No such code, already used, or expired — indistinguishable on purpose.
    Invalid,
    /// The code was valid and is burned now, but the caller's check refused it (wrong PKCE
    /// verifier, another client): nothing was issued.
    Refused(E),
    Issued {
        grant: TokenGrant,
        issued: IssuedOauthToken,
    },
}

impl OauthStore {
    /// Redeems a code exactly once. `check` decides, on the burned code, whether to issue and
    /// with which grant; even its refusal keeps the code burned (single attempt, so a verifier
    /// cannot be brute-forced against a live code).
    ///
    /// A **used** code presented again is a replay (RFC 6749 §4.1.2): every token its first
    /// redemption issued is revoked — the code row carries that redemption's `family_id`
    /// (m0022) — and the answer is [`CodeRedemption::Invalid`], like any other bad code.
    pub async fn redeem_code<E>(
        &self,
        code: &Secret,
        check: impl FnOnce(&OauthCode) -> Result<TokenGrant, E>,
        access_ttl: Duration,
        refresh_ttl: Option<Duration>,
    ) -> Result<CodeRedemption<E>, StoreError> {
        let ctx = "oauth::redeem_code";
        let hash = sha256_hex(code.expose_for_hashing());
        // A fresh family: nobody can rotate or revoke it before this transaction commits, so
        // the winner needs no family lock.
        let family_id = Uuid::new_v4();
        let txn = begin_read_committed(&self.db, ctx).await?;
        let won = oauth_codes::Entity::update_many()
            .col_expr(oauth_codes::Column::Used, Expr::value(true))
            .col_expr(oauth_codes::Column::FamilyId, Expr::value(family_id))
            .filter(oauth_codes::Column::CodeHash.eq(hash.as_str()))
            .filter(oauth_codes::Column::Used.eq(false))
            .filter(Expr::col(oauth_codes::Column::ExpiresAt).gt(Expr::current_timestamp()))
            .exec_with_returning(&txn)
            .await
            .map_err(db_err(ctx))?;
        let Some(row) = won.into_iter().next() else {
            let replayed = oauth_codes::Entity::find_by_id(hash)
                .one(&txn)
                .await
                .map_err(db_err(ctx))?
                .filter(|row| row.used)
                .and_then(|row| row.family_id);
            if let Some(family) = replayed {
                lock_family(&txn, family).await?;
                revoke_family_in(&txn, family).await?;
            }
            txn.commit().await.map_err(db_err(ctx))?;
            return Ok(CodeRedemption::Invalid);
        };

        let outcome = match check(&code_to_model(row)) {
            Err(refusal) => CodeRedemption::Refused(refusal),
            Ok(grant) => {
                let issued =
                    insert_token(&txn, grant.clone(), family_id, access_ttl, refresh_ttl).await?;
                CodeRedemption::Issued { grant, issued }
            }
        };
        txn.commit().await.map_err(db_err(ctx))?;
        Ok(outcome)
    }

    /// Rotates a refresh token of `client_id` exactly once. `Ok(None)` for "no such token",
    /// "another client's" and "expired" alike. A **revoked** token is different: it was
    /// already rotated away (or its family killed), so presenting it again is reuse — the whole
    /// family is revoked (RFC 9700 §6.1, see `oauth_tokens`' module doc) before `Ok(None)`.
    /// The loser of two concurrent rotations lands there too, after the winner committed its
    /// new pair, so a raced token leaves no live pair behind.
    pub async fn rotate_refresh_token(
        &self,
        refresh_token: &Secret,
        client_id: Uuid,
    ) -> Result<Option<IssuedOauthToken>, StoreError> {
        let ctx = "oauth::rotate_refresh_token";
        let hash = sha256_hex(refresh_token.expose_for_hashing());
        let txn = begin_read_committed(&self.db, ctx).await?;
        // A plain read for the family only; every decision below is made under its lock.
        let Some(presented) = oauth_tokens::Entity::find()
            .filter(oauth_tokens::Column::RefreshTokenHash.eq(hash.as_str()))
            .one(&txn)
            .await
            .map_err(db_err(ctx))?
        else {
            txn.commit().await.map_err(db_err(ctx))?;
            return Ok(None);
        };
        lock_family(&txn, presented.family_id).await?;
        let won = oauth_tokens::Entity::update_many()
            .col_expr(oauth_tokens::Column::Revoked, Expr::value(true))
            .filter(oauth_tokens::Column::RefreshTokenHash.eq(hash.as_str()))
            .filter(oauth_tokens::Column::Revoked.eq(false))
            .filter(oauth_tokens::Column::ClientId.eq(client_id))
            .filter(
                Condition::any()
                    .add(oauth_tokens::Column::RefreshExpiresAt.is_null())
                    .add(
                        Expr::col(oauth_tokens::Column::RefreshExpiresAt)
                            .gt(Expr::current_timestamp()),
                    ),
            )
            .exec_with_returning(&txn)
            .await
            .map_err(db_err(ctx))?;
        let Some(row) = won.into_iter().next() else {
            let reused = oauth_tokens::Entity::find()
                .filter(oauth_tokens::Column::RefreshTokenHash.eq(hash.as_str()))
                .one(&txn)
                .await
                .map_err(db_err(ctx))?
                .filter(|row| row.revoked);
            if reused.is_some() {
                revoke_family_in(&txn, presented.family_id).await?;
            }
            txn.commit().await.map_err(db_err(ctx))?;
            return Ok(None);
        };

        let issued = rotate_in(&txn, row).await?;
        txn.commit().await.map_err(db_err(ctx))?;
        Ok(Some(issued))
    }
}

/// Both redemptions rely on READ COMMITTED's per-statement snapshot: a statement run after
/// waiting on a lock (the family's, a burned row's) must see what the holder committed — under
/// REPEATABLE READ it would fail with a serialization error instead. Pinned, not left to the
/// server's `default_transaction_isolation`.
async fn begin_read_committed(
    db: &DatabaseConnection,
    ctx: &'static str,
) -> Result<DatabaseTransaction, StoreError> {
    db.begin_with_config(Some(IsolationLevel::ReadCommitted), None)
        .await
        .map_err(db_err(ctx))
}

/// Issues the successor of the just-burned `row` in its family, carrying each TTL *duration*
/// forward (never an absolute deadline — `server::oauth::refresh` bounds the family's age).
async fn rotate_in(
    txn: &DatabaseTransaction,
    row: oauth_tokens::Model,
) -> Result<IssuedOauthToken, StoreError> {
    let created_at = row.created_at.with_timezone(&Utc);
    let access_ttl = (row.access_expires_at.with_timezone(&Utc) - created_at)
        .to_std()
        .map_err(|e| StoreError::Internal(format!("oauth_tokens: negative access TTL: {e}")))?;
    let refresh_ttl = row
        .refresh_expires_at
        .map(|exp| (exp.with_timezone(&Utc) - created_at).to_std())
        .transpose()
        .map_err(|e| StoreError::Internal(format!("oauth_tokens: negative refresh TTL: {e}")))?;
    let grant = TokenGrant {
        client_id: row.client_id,
        user_id: row.user_id,
        grant_id: row.grant_id,
        scope: row.scope,
        resource: row.resource,
    };
    insert_token(txn, grant, row.family_id, access_ttl, refresh_ttl).await
}
