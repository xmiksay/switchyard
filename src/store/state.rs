//! `state_entries` façade — the script state store (design §5, *Stav*), partitioned by
//! [`Scope`]: the space (`owner_id IS NULL`) is one partition, each personal space another. Raw
//! SQL throughout: the writes are an upsert with conditional version logic.
//!
//! **Every write takes a per-scope advisory lock** (`pg_advisory_xact_lock`) for its transaction,
//! which makes the key-count limit exact and `cas` with `expected_version = 0` a true "create only
//! if absent" under concurrency. Reads take no lock. An expired row is absent everywhere until
//! [`StateStore::purge_expired`] removes it.
//!
//! **Versions come from the global `state_entry_version` sequence**, never `old + 1`, so a
//! recreated entry never reuses a version a stale `cas` could match (ABA). They are strictly
//! increasing per address but not contiguous.
//!
//! `hash` entries are argon2id PHC strings, hashed and verified on the blocking pool.

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, QueryResult, Statement,
    TransactionTrait,
};
use serde_json::Value;

use crate::model::{
    Scope, StateCompareOutcome, StateEntry, StateMode, StateWrite, StateWriteOutcome,
};

use super::{StoreError, db_err};

/// First key of the two-key advisory lock — keeps state locks apart from any other advisory lock
/// in the database (`db::run_migrations_locked` uses the single-key form).
const LOCK_CLASS: i32 = 0x5359_5354; // "SYST"

const LIVE: &str = "(expires_at IS NULL OR expires_at > now())";

#[derive(Clone)]
pub struct StateStore {
    db: DatabaseConnection,
}

/// How a write decides whether it may proceed.
#[derive(Debug, Clone, Copy)]
enum Guard {
    /// `state_set`: unconditional.
    Always,
    /// `state_cas`: the live entry's version must equal this; `0` means "no live entry".
    Expect(i64),
}

impl Guard {
    /// Whether a write may proceed over an entry at `old_version` (`live` false: absent/expired).
    fn allows(self, old_version: i64, live: bool) -> bool {
        match self {
            Guard::Always => true,
            Guard::Expect(0) => !live,
            Guard::Expect(v) => live && old_version == v,
        }
    }
}

impl StateStore {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// The live entry, if any. A `hash` entry comes back with `value: None`.
    pub async fn get(
        &self,
        owner: Scope,
        namespace: &str,
        key: &str,
    ) -> Result<Option<StateEntry>, StoreError> {
        let row = self
            .db
            .query_one(stmt(
                &format!(
                    "SELECT mode, value, version FROM state_entries \
                     WHERE owner_id IS NOT DISTINCT FROM $1 AND namespace = $2 AND key = $3 AND {LIVE}"
                ),
                vec![owner.owner_id().into(), namespace.into(), key.into()],
            ))
            .await
            .map_err(db_err("state::get"))?;
        row.map(|r| entry_from_row(&r)).transpose()
    }

    /// `state_set`: writes unconditionally and returns the new version, unless creating the key
    /// would exceed `max_keys` live keys for `owner`.
    pub async fn set(
        &self,
        owner: Scope,
        namespace: &str,
        key: &str,
        write: StateWrite,
        ttl_ms: Option<i64>,
        max_keys: u64,
    ) -> Result<StateWriteOutcome, StoreError> {
        self.write(
            owner,
            namespace,
            key,
            write,
            ttl_ms,
            max_keys,
            Guard::Always,
        )
        .await
    }

    /// `state_cas`: writes only when the live entry's version equals `expected_version`, where
    /// `0` means "only if the key does not exist".
    #[allow(clippy::too_many_arguments)]
    pub async fn cas(
        &self,
        owner: Scope,
        namespace: &str,
        key: &str,
        expected_version: i64,
        write: StateWrite,
        ttl_ms: Option<i64>,
        max_keys: u64,
    ) -> Result<StateWriteOutcome, StoreError> {
        let guard = Guard::Expect(expected_version);
        self.write(owner, namespace, key, write, ttl_ms, max_keys, guard)
            .await
    }

    /// Removes the entry (live or expired). `true` when a live entry was removed.
    pub async fn delete(
        &self,
        owner: Scope,
        namespace: &str,
        key: &str,
    ) -> Result<bool, StoreError> {
        let ctx = "state::delete";
        let txn = self.db.begin().await.map_err(db_err(ctx))?;
        lock_owner(&txn, owner, ctx).await?;
        let row = txn
            .query_one(stmt(
                &format!(
                    "WITH gone AS (DELETE FROM state_entries \
                     WHERE owner_id IS NOT DISTINCT FROM $1 AND namespace = $2 AND key = $3 RETURNING expires_at) \
                     SELECT count(*) FILTER (WHERE {LIVE}) AS live FROM gone"
                ),
                vec![owner.owner_id().into(), namespace.into(), key.into()],
            ))
            .await
            .map_err(db_err(ctx))?;
        let live: i64 = match row {
            Some(r) => r.try_get("", "live").map_err(db_err(ctx))?,
            None => 0,
        };
        txn.commit().await.map_err(db_err(ctx))?;
        Ok(live > 0)
    }

    /// `state_compare`: verifies `candidate` against a live `hash` entry.
    pub async fn compare(
        &self,
        owner: Scope,
        namespace: &str,
        key: &str,
        candidate: &str,
    ) -> Result<StateCompareOutcome, StoreError> {
        let row = self
            .db
            .query_one(stmt(
                &format!(
                    "SELECT mode, hash FROM state_entries \
                     WHERE owner_id IS NOT DISTINCT FROM $1 AND namespace = $2 AND key = $3 AND {LIVE}"
                ),
                vec![owner.owner_id().into(), namespace.into(), key.into()],
            ))
            .await
            .map_err(db_err("state::compare"))?;
        let Some(row) = row else {
            return Ok(StateCompareOutcome::Missing);
        };
        let mode: String = row.try_get("", "mode").map_err(db_err("state::compare"))?;
        if parse_mode(&mode)? != StateMode::Hash {
            return Ok(StateCompareOutcome::NotHash);
        }
        let stored: Option<String> = row.try_get("", "hash").map_err(db_err("state::compare"))?;
        let stored =
            stored.ok_or_else(|| StoreError::Malformed("hash entry without hash".into()))?;
        let candidate = candidate.to_owned();
        let matched = tokio::task::spawn_blocking(move || verify(&stored, &candidate))
            .await
            .map_err(|e| StoreError::Internal(format!("argon2 verify task: {e}")))??;
        Ok(if matched {
            StateCompareOutcome::Match
        } else {
            StateCompareOutcome::NoMatch
        })
    }

    /// Deletes every expired entry; returns how many. Called by the retention sweep.
    pub async fn purge_expired(&self) -> Result<u64, StoreError> {
        let res = self
            .db
            .execute(stmt(
                "DELETE FROM state_entries WHERE expires_at IS NOT NULL AND expires_at <= now()",
                vec![],
            ))
            .await
            .map_err(db_err("state::purge_expired"))?;
        Ok(res.rows_affected())
    }

    #[allow(clippy::too_many_arguments)]
    async fn write(
        &self,
        owner: Scope,
        namespace: &str,
        key: &str,
        write: StateWrite,
        ttl_ms: Option<i64>,
        max_keys: u64,
        guard: Guard,
    ) -> Result<StateWriteOutcome, StoreError> {
        let mode = write.mode();
        let (value, hash) = match write {
            StateWrite::Value(v) => (Some(v), None),
            StateWrite::Hash(plain) => {
                // A `cas` that has already lost its race must not pay for a KDF. This unlocked
                // pre-read only short-circuits; the guard is re-checked under the lock below.
                if let Guard::Expect(_) = guard {
                    let (old_version, live) = version_of(&self.db, owner, namespace, key).await?;
                    if !guard.allows(old_version, live) {
                        return Ok(StateWriteOutcome::VersionMismatch);
                    }
                }
                let hashed = tokio::task::spawn_blocking(move || hash_secret(&plain))
                    .await
                    .map_err(|e| StoreError::Internal(format!("argon2 hash task: {e}")))??;
                (None, Some(hashed))
            }
        };

        let ctx = "state::write";
        let txn = self.db.begin().await.map_err(db_err(ctx))?;
        lock_owner(&txn, owner, ctx).await?;

        let (old_version, live) = version_of(&txn, owner, namespace, key).await?;

        if !guard.allows(old_version, live) {
            return Ok(StateWriteOutcome::VersionMismatch);
        }

        if !live {
            let count = txn
                .query_one(stmt(
                    &format!(
                        "SELECT count(*) AS n FROM state_entries WHERE owner_id IS NOT DISTINCT FROM $1 AND {LIVE}"
                    ),
                    vec![owner.owner_id().into()],
                ))
                .await
                .map_err(db_err(ctx))?;
            let n: i64 = match count {
                Some(r) => r.try_get("", "n").map_err(db_err(ctx))?,
                None => 0,
            };
            if u64::try_from(n).unwrap_or(u64::MAX) >= max_keys {
                return Ok(StateWriteOutcome::KeyLimit);
            }
        }

        let row = txn
            .query_one(stmt(
                "INSERT INTO state_entries \
                    (scope_kind, owner_id, namespace, key, mode, value, hash, version, expires_at) \
                 VALUES ($8, $1, $2, $3, $4, $5, $6, nextval('state_entry_version'), \
                         CASE WHEN $7::bigint IS NULL THEN NULL \
                              ELSE now() + ($7::bigint * interval '1 millisecond') END) \
                 ON CONFLICT ON CONSTRAINT ux_state_entries_address DO UPDATE SET \
                    mode = EXCLUDED.mode, value = EXCLUDED.value, hash = EXCLUDED.hash, \
                    version = EXCLUDED.version, expires_at = EXCLUDED.expires_at, updated_at = now() \
                 RETURNING version",
                vec![
                    owner.owner_id().into(),
                    namespace.into(),
                    key.into(),
                    mode.as_str().into(),
                    value.into(),
                    hash.into(),
                    ttl_ms.into(),
                    owner.kind().as_db().into(),
                ],
            ))
            .await
            .map_err(db_err(ctx))?
            .ok_or_else(|| StoreError::Internal("state upsert returned no row".into()))?;
        let new_version: i64 = row.try_get("", "version").map_err(db_err(ctx))?;
        txn.commit().await.map_err(db_err(ctx))?;
        Ok(StateWriteOutcome::Written(new_version))
    }
}

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, sql, values)
}

fn parse_mode(s: &str) -> Result<StateMode, StoreError> {
    StateMode::parse(s).ok_or_else(|| StoreError::Malformed(format!("state mode {s:?}")))
}

fn entry_from_row(row: &QueryResult) -> Result<StateEntry, StoreError> {
    let ctx = "state::get";
    let mode: String = row.try_get("", "mode").map_err(db_err(ctx))?;
    let mode = parse_mode(&mode)?;
    let value: Option<Value> = row.try_get("", "value").map_err(db_err(ctx))?;
    let version: i64 = row.try_get("", "version").map_err(db_err(ctx))?;
    Ok(StateEntry {
        mode,
        // Never hand a hash entry's (null) value column up as if it were readable data.
        value: if mode == StateMode::Hash { None } else { value },
        version,
    })
}

/// Takes the per-scope write lock until `txn` ends. Every write — `delete` included — must call
/// this first: a lock-free write can interleave with a locked `cas` between its version read and
/// its upsert, so both report success with no serial order to explain the result.
async fn lock_owner(
    txn: &DatabaseTransaction,
    owner: Scope,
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

/// The entry's version and whether it is live; `(0, false)` when there is no row.
async fn version_of<C: ConnectionTrait>(
    conn: &C,
    owner: Scope,
    namespace: &str,
    key: &str,
) -> Result<(i64, bool), StoreError> {
    let ctx = "state::version_of";
    let row = conn
        .query_one(stmt(
            &format!(
                "SELECT version, {LIVE} AS live FROM state_entries \
                 WHERE owner_id IS NOT DISTINCT FROM $1 AND namespace = $2 AND key = $3"
            ),
            vec![owner.owner_id().into(), namespace.into(), key.into()],
        ))
        .await
        .map_err(db_err(ctx))?;
    match row {
        Some(r) => Ok((
            r.try_get::<i64>("", "version").map_err(db_err(ctx))?,
            r.try_get::<bool>("", "live").map_err(db_err(ctx))?,
        )),
        None => Ok((0, false)),
    }
}

fn hash_secret(plain: &str) -> Result<String, StoreError> {
    Argon2::default()
        .hash_password(plain.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| StoreError::Internal(format!("hashing state value: {e}")))
}

fn verify(stored: &str, candidate: &str) -> Result<bool, StoreError> {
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
