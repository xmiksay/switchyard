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
//! **Lock order** — every transaction here takes what it needs of these, in this order, and
//! never one out of it:
//! 1. the token family's advisory lock (`oauth_tokens::lock_family`) — every rotation and
//!    revocation, so a revocation never runs beside a rotation whose successor its snapshot
//!    cannot see;
//! 2. the user's row `FOR SHARE` ([`hold_owner`]) — so `user disable` (`set_disabled`, then the
//!    token delete) either waits for a redemption in flight, and its delete then sees the new
//!    pair, or the redemption sees the user disabled and issues nothing;
//! 3. the MCP grant's row `FOR KEY SHARE` — the lock the new pair's foreign key would take
//!    anyway, taken before the burned row: a grant delete (`/api/grants` revoke, the retention
//!    sweep, a failed IdP refresh) locks the grant, then cascades onto its tokens and codes, so a
//!    redemption that locked its row first and then met the grant in its insert's key check
//!    would wait on the delete while the delete waits on that row;
//! 4. the code or token row itself — one row: a burn names it by its key, and a revocation
//!    (`oauth_tokens::revoke_family_in`) reaches only the family's one unrevoked row.
//!
//! Against the deletes that cascade onto these rows this is why no cycle forms: a delete of the
//! user or the grant locks that parent row before any child row, and a redemption holds the
//! parent (steps 2–3) before its one child row, so whichever comes second waits holding no row
//! the first needs. The bulk deletes that take no parent lock — `user disable`'s token delete
//! (after `disabled_at`, see step 2) and the retention purge of dead families — meet at most one
//! row a transaction here holds, and that transaction waits on nothing they hold. Postgres takes
//! a cascade's row locks in an order of its own choosing, so ordering ours (`ORDER BY id`) would
//! prove nothing; holding one row at most does. `tests/it/oauth_family_lock` drives the grant
//! delete into a rotation that holds step 3.
//!
//! The new pair's insert also references its `oauth_clients` row (`ON DELETE CASCADE`), and that
//! key check comes *after* the burned row — the argument above holds only because no code path
//! deletes a client today. One that does must lock the client first in every redemption (a step
//! between 3 and 4) or it can deadlock with one. The bulk deletes among themselves — the
//! retention purges, `delete_all_for_user`, a grant's cascade — are not ordered either and may
//! deadlock with each other; Postgres detects that and fails one side (the sweep logs it and
//! retries on its next pass, `user disable` reports the error and can be run again).
//!
//! A code's owner and grant are only known from its row, so [`OauthStore::redeem_code`] reads it
//! unlocked first (both columns never change); its replay path runs in a transaction of its own
//! that takes only 1 and 4.
//!
//! **Expiry is checked at statement time** (`statement_timestamp()`), never at the transaction's
//! start (`now()`/`current_timestamp`): a redemption may wait on the family or the user lock past
//! the moment its code or token expired, and must then refuse it (#76).

use std::time::Duration;

use chrono::Utc;
use sea_orm::sea_query::{Expr, LockType, SimpleExpr};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseTransaction, EntityTrait, QueryFilter, QuerySelect,
};
use uuid::Uuid;

use crate::entity::{grants, oauth_codes, oauth_tokens, users};
use crate::secret::Secret;

use super::oauth::{OauthCode, OauthStore, code_to_model};
use super::oauth_tokens::{
    ABSOLUTE_FAMILY_TTL_DAYS, IssuedOauthToken, TokenGrant, begin_read_committed, insert_token,
    lock_family, revoke_family_in,
};
use super::{StoreError, db_err, sha256_hex, stmt};

/// The time an expiry is compared with — this statement's start, see the module doc.
fn statement_time() -> SimpleExpr {
    Expr::cust("statement_timestamp()")
}

/// Whether family `$1` began less than `$2` days ([`ABSOLUTE_FAMILY_TTL_DAYS`]) before this
/// statement. Its first row cannot change under the family lock.
const FAMILY_YOUNG: &str = "(SELECT min(f.created_at) FROM oauth_tokens f WHERE f.family_id = $1) \
     > statement_timestamp() - make_interval(days => $2)";

/// [`FAMILY_YOUNG`] on its own, inside the rotation that holds the family's lock.
async fn family_young(txn: &DatabaseTransaction, family_id: Uuid) -> Result<bool, StoreError> {
    let ctx = "oauth::family_young";
    txn.query_one(stmt(
        &format!("SELECT {FAMILY_YOUNG} AS young"),
        vec![family_id.into(), ABSOLUTE_FAMILY_TTL_DAYS.into()],
    ))
    .await
    .map_err(db_err(ctx))?
    .ok_or_else(|| StoreError::Internal(format!("{ctx}: no row")))?
    .try_get("", "young")
    .map_err(db_err(ctx))
}

/// What [`OauthStore::redeem_code`] made of a presented code.
#[derive(Debug)]
pub enum CodeRedemption<E> {
    /// No such code, already used, expired, or its user disabled or grant revoked —
    /// indistinguishable on purpose.
    Invalid,
    /// The code was valid and is burned now, but the caller's check refused it (wrong PKCE
    /// verifier, another client): nothing was issued.
    Refused(E),
    Issued {
        grant: TokenGrant,
        issued: IssuedOauthToken,
    },
}

/// The first attempt at a code: finished, or a replay (used, or lost the race to burn it) that
/// [`OauthStore::revoke_code_family`] answers in a transaction of its own.
enum Attempt<E> {
    Done(CodeRedemption<E>),
    Replay,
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
        let hash = sha256_hex(code.expose_for_hashing());
        match self
            .attempt_code(&hash, check, access_ttl, refresh_ttl)
            .await?
        {
            Attempt::Done(outcome) => Ok(outcome),
            Attempt::Replay => {
                self.revoke_code_family(&hash).await?;
                Ok(CodeRedemption::Invalid)
            }
        }
    }

    async fn attempt_code<E>(
        &self,
        hash: &str,
        check: impl FnOnce(&OauthCode) -> Result<TokenGrant, E>,
        access_ttl: Duration,
        refresh_ttl: Option<Duration>,
    ) -> Result<Attempt<E>, StoreError> {
        let ctx = "oauth::redeem_code";
        let txn = begin_read_committed(&self.db, ctx).await?;
        let Some(seen) = oauth_codes::Entity::find_by_id(hash)
            .one(&txn)
            .await
            .map_err(db_err(ctx))?
        else {
            txn.commit().await.map_err(db_err(ctx))?;
            return Ok(Attempt::Done(CodeRedemption::Invalid));
        };
        if seen.used {
            txn.commit().await.map_err(db_err(ctx))?;
            return Ok(Attempt::Replay);
        }
        if !hold_owner(&txn, seen.user_id, seen.grant_id).await? {
            txn.commit().await.map_err(db_err(ctx))?;
            return Ok(Attempt::Done(CodeRedemption::Invalid));
        }
        // A fresh family: nobody can rotate or revoke it before this transaction commits, so
        // the winner needs no family lock.
        let family_id = Uuid::new_v4();
        let won = oauth_codes::Entity::update_many()
            .col_expr(oauth_codes::Column::Used, Expr::value(true))
            .col_expr(oauth_codes::Column::FamilyId, Expr::value(family_id))
            .filter(oauth_codes::Column::CodeHash.eq(hash))
            .filter(oauth_codes::Column::Used.eq(false))
            .filter(Expr::col(oauth_codes::Column::ExpiresAt).gt(statement_time()))
            .exec_with_returning(&txn)
            .await
            .map_err(db_err(ctx))?;
        let Some(row) = won.into_iter().next() else {
            // Lost the race (or expired): nothing done here; the replay path decides.
            txn.commit().await.map_err(db_err(ctx))?;
            return Ok(Attempt::Replay);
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
        Ok(Attempt::Done(outcome))
    }

    /// The replay answer: revokes what the used code's redemption issued (nothing for an
    /// expired, never-redeemed code).
    async fn revoke_code_family(&self, hash: &str) -> Result<(), StoreError> {
        let ctx = "oauth::redeem_code";
        let txn = begin_read_committed(&self.db, ctx).await?;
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
        txn.commit().await.map_err(db_err(ctx))
    }

    /// Rotates a refresh token of `client_id` exactly once. `Ok(None)` for "no such token",
    /// "another client's", "expired", a family past [`ABSOLUTE_FAMILY_TTL_DAYS`], and a disabled
    /// user or revoked grant alike — none of them burns the token or mints one; a family past its
    /// lifetime is revoked whole (not as reuse: it is over either way). A **revoked**
    /// token is different, whichever client presents it: it was already rotated away (or its
    /// family killed), so presenting it again is reuse — the whole family is revoked (RFC 9700
    /// §6.1, see `oauth_tokens`' module doc) before `Ok(None)`. The loser of two concurrent
    /// rotations lands there too, after the winner committed its new pair, so a raced token
    /// leaves no live pair behind. `client_id` is `None` for a value that is no uuid.
    pub async fn rotate_refresh_token(
        &self,
        refresh_token: &Secret,
        client_id: Option<Uuid>,
    ) -> Result<Option<IssuedOauthToken>, StoreError> {
        let ctx = "oauth::rotate_refresh_token";
        let hash = sha256_hex(refresh_token.expose_for_hashing());
        let txn = begin_read_committed(&self.db, ctx).await?;
        let find = || {
            oauth_tokens::Entity::find()
                .filter(oauth_tokens::Column::RefreshTokenHash.eq(hash.as_str()))
                .one(&txn)
        };
        // An unlocked read for the family only; what is decided is read again under its lock.
        let Some(seen) = find().await.map_err(db_err(ctx))? else {
            txn.commit().await.map_err(db_err(ctx))?;
            return Ok(None);
        };
        lock_family(&txn, seen.family_id).await?;
        let current = find().await.map_err(db_err(ctx))?;
        let Some(current) = current else {
            txn.commit().await.map_err(db_err(ctx))?;
            return Ok(None);
        };
        if current.revoked {
            revoke_family_in(&txn, current.family_id).await?;
            txn.commit().await.map_err(db_err(ctx))?;
            return Ok(None);
        }
        if client_id != Some(current.client_id)
            || !hold_owner(&txn, current.user_id, current.grant_id).await?
        {
            txn.commit().await.map_err(db_err(ctx))?;
            return Ok(None);
        }
        if !family_young(&txn, current.family_id).await? {
            // Past its absolute lifetime: refused before the burn — nothing is minted and this is
            // no reuse — but the family ends here, so its last access token stops resolving and
            // its MCP grant goes with the next retention sweep like any revoked family's.
            revoke_family_in(&txn, current.family_id).await?;
            txn.commit().await.map_err(db_err(ctx))?;
            return Ok(None);
        }
        let won = oauth_tokens::Entity::update_many()
            .col_expr(oauth_tokens::Column::Revoked, Expr::value(true))
            .filter(oauth_tokens::Column::Id.eq(current.id))
            .filter(oauth_tokens::Column::Revoked.eq(false))
            // A row without a refresh expiry has no refresh token (`insert_token`), so it never
            // gets here; were one forged, it is refused rather than read as "never expires".
            .filter(Expr::col(oauth_tokens::Column::RefreshExpiresAt).gt(statement_time()))
            // Again in the burn: a family that crossed its limit since `family_young` stays
            // unburned, and its next presentation revokes it above.
            .filter(Expr::cust_with_values(
                FAMILY_YOUNG,
                [
                    sea_orm::Value::from(current.family_id),
                    ABSOLUTE_FAMILY_TTL_DAYS.into(),
                ],
            ))
            .exec_with_returning(&txn)
            .await
            .map_err(db_err(ctx))?;
        let issued = match won.into_iter().next() {
            Some(row) => Some(rotate_in(&txn, row).await?),
            None => None, // expired, or past its lifetime since `family_young`
        };
        txn.commit().await.map_err(db_err(ctx))?;
        Ok(issued)
    }
}

/// Takes steps 2 and 3 of the module's lock order for a code or token of `user_id` (and its MCP
/// grant): `false` when the user is disabled or gone, or the grant revoked — then nothing may be
/// issued.
async fn hold_owner(
    txn: &DatabaseTransaction,
    user_id: Uuid,
    grant_id: Option<Uuid>,
) -> Result<bool, StoreError> {
    let ctx = "oauth::hold_owner";
    let user = users::Entity::find_by_id(user_id)
        .lock(LockType::Share)
        .one(txn)
        .await
        .map_err(db_err(ctx))?;
    if !user.is_some_and(|u| u.disabled_at.is_none()) {
        return Ok(false);
    }
    let Some(grant_id) = grant_id else {
        return Ok(true);
    };
    let grant = grants::Entity::find_by_id(grant_id)
        .lock(LockType::KeyShare)
        .one(txn)
        .await
        .map_err(db_err(ctx))?;
    Ok(grant.is_some())
}

/// Issues the successor of the just-burned `row` in its family, carrying each TTL *duration*
/// forward (never an absolute deadline — the burn's filter bounds the family's age).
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
