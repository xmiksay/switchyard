//! SQL helpers of [`super::state::StateStore`] — split out to keep that file under the line cap.

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, QueryResult, Statement};
use serde_json::Value;

use crate::model::{StateEntry, StateMode, StatePartition};

use super::{StoreError, db_err};

/// First key of the two-key advisory lock — keeps state locks apart from any other advisory lock
/// in the database (`db::run_migrations_locked` uses the single-key form).
const LOCK_CLASS: i32 = 0x5359_5354; // "SYST"

pub(super) const LIVE: &str = "(expires_at IS NULL OR expires_at > now())";

/// The entry a partition sees at `(namespace, key)`: its layer's own row (a tombstone hides the
/// key), else the scope's. `$1` owner, `$2` namespace, `$3` key, `$4` layer (NULL: none).
pub(super) const EFFECTIVE: &str = "FROM state_entries \
     WHERE owner_id IS NOT DISTINCT FROM $1 AND namespace = $2 AND key = $3 \
       AND (layer = $4 OR layer IS NULL) AND (expires_at IS NULL OR expires_at > now()) \
     ORDER BY layer NULLS LAST LIMIT 1";

/// How a write decides whether it may proceed.
#[derive(Debug, Clone, Copy)]
pub(super) enum Guard {
    /// `state_set`: unconditional.
    Always,
    /// `state_cas`: the live entry's version must equal this; `0` means "no live entry".
    Expect(i64),
}

impl Guard {
    /// Whether a write may proceed over an entry at `old_version` (`live` false: absent/expired).
    pub(super) fn allows(self, old_version: i64, live: bool) -> bool {
        match self {
            Guard::Always => true,
            Guard::Expect(0) => !live,
            Guard::Expect(v) => live && old_version == v,
        }
    }
}

pub(super) fn address(p: StatePartition, namespace: &str, key: &str) -> Vec<sea_orm::Value> {
    vec![
        p.scope.owner_id().into(),
        namespace.into(),
        key.into(),
        p.layer_id().into(),
    ]
}

pub(super) fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, sql, values)
}

pub(super) fn parse_mode(s: &str) -> Result<StateMode, StoreError> {
    StateMode::parse(s).ok_or_else(|| StoreError::Malformed(format!("state mode {s:?}")))
}

/// The entry of an effective row; `None` for a layer's tombstone.
pub(super) fn entry_from_row(row: &QueryResult) -> Result<Option<StateEntry>, StoreError> {
    let ctx = "state::get";
    let mode: String = row.try_get("", "mode").map_err(db_err(ctx))?;
    if mode == TOMBSTONE {
        return Ok(None);
    }
    let mode = parse_mode(&mode)?;
    let value: Option<Value> = row.try_get("", "value").map_err(db_err(ctx))?;
    let version: i64 = row.try_get("", "version").map_err(db_err(ctx))?;
    Ok(Some(StateEntry {
        mode,
        // Never hand a hash entry's (null) value column up as if it were readable data.
        value: if mode == StateMode::Hash { None } else { value },
        version,
    }))
}

/// A layer's deletion of a key (m0005): hides the scope's entry from that layer only.
pub(super) const TOMBSTONE: &str = "tombstone";

/// Takes the per-scope write lock until `txn` ends. Every write — `delete` included — must call
/// this first: a lock-free write can interleave with a locked `cas` between its version read and
/// its upsert, so both report success with no serial order to explain the result.
pub(super) async fn lock_owner(
    txn: &DatabaseTransaction,
    owner: crate::model::Scope,
    ctx: &'static str,
) -> Result<(), StoreError> {
    txn.execute(stmt(
        "SELECT pg_advisory_xact_lock($1, hashtext($2))",
        // The space locks on the nil uuid; no user has it.
        vec![
            LOCK_CLASS.into(),
            owner.owner_id().unwrap_or_default().to_string().into(),
        ],
    ))
    .await
    .map_err(db_err(ctx))?;
    Ok(())
}

/// The effective entry's version and whether one is live; `(0, false)` when there is none.
pub(super) async fn version_of<C: ConnectionTrait>(
    conn: &C,
    p: StatePartition,
    namespace: &str,
    key: &str,
) -> Result<(i64, bool), StoreError> {
    let ctx = "state::version_of";
    let row = conn
        .query_one(stmt(
            &format!("SELECT mode, value, version {EFFECTIVE}"),
            address(p, namespace, key),
        ))
        .await
        .map_err(db_err(ctx))?;
    match row.map(|r| entry_from_row(&r)).transpose()?.flatten() {
        Some(entry) => Ok((entry.version, true)),
        None => Ok((0, false)),
    }
}

/// The live keys a partition holds itself — what `SY_STATE_MAX_KEYS` counts: a layer counts its
/// own rows only, never the scope's it reads through, nor its tombstones.
pub(super) async fn own_keys<C: ConnectionTrait>(
    conn: &C,
    p: StatePartition,
) -> Result<u64, StoreError> {
    let ctx = "state::own_keys";
    let row = conn
        .query_one(stmt(
            &format!(
                "SELECT count(*) AS n FROM state_entries WHERE owner_id IS NOT DISTINCT FROM $1 \
                 AND layer IS NOT DISTINCT FROM $2 AND mode <> 'tombstone' AND {LIVE}"
            ),
            vec![p.scope.owner_id().into(), p.layer_id().into()],
        ))
        .await
        .map_err(db_err(ctx))?;
    let n: i64 = match row {
        Some(r) => r.try_get("", "n").map_err(db_err(ctx))?,
        None => 0,
    };
    Ok(u64::try_from(n).unwrap_or(u64::MAX))
}

pub(super) fn hash_secret(plain: &str) -> Result<String, StoreError> {
    Argon2::default()
        .hash_password(plain.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| StoreError::Internal(format!("hashing state value: {e}")))
}

pub(super) fn verify(stored: &str, candidate: &str) -> Result<bool, StoreError> {
    let parsed = PasswordHash::new(stored)
        .map_err(|e| StoreError::Malformed(format!("stored state hash is unparsable: {e}")))?;
    Ok(Argon2::default()
        .verify_password(candidate.as_bytes(), &parsed)
        .is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_then_verify_round_trips_and_rejects_a_wrong_candidate() {
        let hashed = hash_secret("1234").unwrap();
        assert!(hashed.starts_with("$argon2id$"));
        assert!(verify(&hashed, "1234").unwrap());
        assert!(!verify(&hashed, "4321").unwrap());
    }
}
