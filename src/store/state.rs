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
//!
//! **A draft layer** (roadmap 2c, design §5): a [`StatePartition`] with a `layer` (a pending
//! version id) reads through to its scope's entries, writes only rows of its layer and deletes by
//! writing a `tombstone` there — so unapproved code never overwrites state approved runs read.
//! The key limit counts the layer's own keys (a write that copies a read-through entry into the
//! layer creates one); the per-scope lock covers its writes too. The layer dies with its
//! version's decision (`VersionStore::close`) and is emptied when another author takes the draft
//! over (`VersionStore::update_pending`, issue #84); every read and write of a layer re-checks,
//! under the version row's lock, that it is still pending and its author's
//! (`state_layers::layer_alive`) — refused [`StoreError::NotFound`] otherwise.

use sea_orm::{ConnectionTrait, DatabaseConnection, TransactionTrait};

use crate::model::{
    StateCompareOutcome, StateDeleteOutcome, StateEntry, StateMode, StatePartition, StateTtl,
    StateWrite, StateWriteOutcome,
};

use super::state_admin::{Audit, record};
use super::state_layers::layer_alive;
use super::state_sql::{
    EFFECTIVE, Guard, LIVE, TOMBSTONE, address, entry_from_row, hash_secret, lock_owner,
    parse_mode, stmt, verify, version_of,
};
use super::{StoreError, db_err};

#[derive(Clone)]
pub struct StateStore {
    pub(super) db: DatabaseConnection,
}

impl StateStore {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// The live entry, if any. A `hash` entry comes back with `value: None`.
    pub async fn get(
        &self,
        part: impl Into<StatePartition>,
        namespace: &str,
        key: &str,
    ) -> Result<Option<StateEntry>, StoreError> {
        let part = part.into();
        let query = stmt(
            &format!("SELECT mode, value, version {EFFECTIVE}"),
            address(part, namespace, key),
        );
        let row = self.read_one(part, query, "state::get").await?;
        Ok(row.map(|r| entry_from_row(&r)).transpose()?.flatten())
    }

    /// `state_set`: writes unconditionally and returns the new version, unless creating the key
    /// would exceed `max_keys` live keys for `owner`.
    pub async fn set(
        &self,
        owner: impl Into<StatePartition>,
        namespace: &str,
        key: &str,
        write: StateWrite,
        ttl_ms: Option<i64>,
        max_keys: u64,
    ) -> Result<StateWriteOutcome, StoreError> {
        self.write(
            owner.into(),
            namespace,
            key,
            write,
            StateTtl::Set(ttl_ms),
            max_keys,
            Guard::Always,
            None,
        )
        .await
    }

    /// `state_cas`: writes only when the live entry's version equals `expected_version`, where
    /// `0` means "only if the key does not exist".
    #[allow(clippy::too_many_arguments)]
    pub async fn cas(
        &self,
        owner: impl Into<StatePartition>,
        namespace: &str,
        key: &str,
        expected_version: i64,
        write: StateWrite,
        ttl_ms: Option<i64>,
        max_keys: u64,
    ) -> Result<StateWriteOutcome, StoreError> {
        let guard = Guard::Expect(expected_version);
        self.write(
            owner.into(),
            namespace,
            key,
            write,
            StateTtl::Set(ttl_ms),
            max_keys,
            guard,
            None,
        )
        .await
    }

    /// Removes the entry (live or expired) — in a layer, hides it with a tombstone. `true` when
    /// a live entry was removed (or hidden).
    pub async fn delete(
        &self,
        part: impl Into<StatePartition>,
        namespace: &str,
        key: &str,
    ) -> Result<bool, StoreError> {
        let out = self
            .delete_with(part.into(), namespace, key, None, None)
            .await?;
        Ok(out == StateDeleteOutcome::Deleted)
    }

    /// [`Self::delete`], recording a person's deletion of a live entry in the same transaction.
    /// A person (`audit`) deletes from a draft layer only a live key; a script's tombstone is
    /// written either way — both only while the layer is its author's (`layer_alive`). `expected` (a person's compare-and-delete) is checked under the lock.
    pub(super) async fn delete_with(
        &self,
        part: StatePartition,
        namespace: &str,
        key: &str,
        audit: Option<Audit>,
        expected: Option<i64>,
    ) -> Result<StateDeleteOutcome, StoreError> {
        let ctx = "state::delete";
        let txn = self.db.begin().await.map_err(db_err(ctx))?;
        layer_alive(&txn, part, ctx).await?;
        lock_owner(&txn, part.scope, ctx).await?;
        if let Some(e) = expected {
            let (version, live) = version_of(&txn, part, namespace, key).await?;
            // A missing key is `Missing` whatever the guard says: nothing to compare against.
            if !live {
                return Ok(StateDeleteOutcome::Missing);
            }
            if !Guard::Expect(e).allows(version, live) {
                return Ok(StateDeleteOutcome::VersionMismatch);
            }
        }
        let outcome = |live: bool| {
            if live {
                StateDeleteOutcome::Deleted
            } else {
                StateDeleteOutcome::Missing
            }
        };
        if part.layer.is_some() {
            let (_, live) = version_of(&txn, part, namespace, key).await?;
            if !live && audit.is_some() {
                // Nothing to hide: dropping `txn` rolls back, no tombstone, no audit row.
                return Ok(StateDeleteOutcome::Missing);
            }
            txn.execute(stmt(
                "INSERT INTO state_entries \
                    (scope_kind, owner_id, namespace, key, mode, version, layer) \
                 VALUES ($5, $1, $2, $3, 'tombstone', nextval('state_entry_version'), $4) \
                 ON CONFLICT ON CONSTRAINT ux_state_entries_address DO UPDATE SET \
                    mode = 'tombstone', value = NULL, hash = NULL, version = EXCLUDED.version, \
                    expires_at = NULL, updated_at = now()",
                {
                    let mut v = address(part, namespace, key);
                    v.push(part.scope.kind().as_db().into());
                    v
                },
            ))
            .await
            .map_err(db_err(ctx))?;
            if live && let Some(a) = audit {
                record(&txn, part, namespace, key, a, None).await?;
            }
            txn.commit().await.map_err(db_err(ctx))?;
            return Ok(outcome(live));
        }
        let row = txn
            .query_one(stmt(
                &format!(
                    "WITH gone AS (DELETE FROM state_entries \
                     WHERE owner_id IS NOT DISTINCT FROM $1 AND namespace = $2 AND key = $3 \
                       AND layer IS NULL RETURNING expires_at) \
                     SELECT count(*) FILTER (WHERE {LIVE}) AS live FROM gone"
                ),
                vec![part.scope.owner_id().into(), namespace.into(), key.into()],
            ))
            .await
            .map_err(db_err(ctx))?;
        let live: i64 = match row {
            Some(r) => r.try_get("", "live").map_err(db_err(ctx))?,
            None => 0,
        };
        if live > 0
            && let Some(a) = audit
        {
            record(&txn, part, namespace, key, a, None).await?;
        }
        txn.commit().await.map_err(db_err(ctx))?;
        Ok(outcome(live > 0))
    }

    /// `state_compare`: verifies `candidate` against a live `hash` entry.
    pub async fn compare(
        &self,
        part: impl Into<StatePartition>,
        namespace: &str,
        key: &str,
        candidate: &str,
    ) -> Result<StateCompareOutcome, StoreError> {
        let part = part.into();
        let query = stmt(
            &format!("SELECT mode, hash {EFFECTIVE}"),
            address(part, namespace, key),
        );
        let row = self.read_one(part, query, "state::compare").await?;
        let Some(row) = row else {
            return Ok(StateCompareOutcome::Missing);
        };
        let mode: String = row.try_get("", "mode").map_err(db_err("state::compare"))?;
        if mode == TOMBSTONE {
            return Ok(StateCompareOutcome::Missing);
        }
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

    /// The one write path of `set`, `cas` and a person's edit (`audit`: recorded in the write's
    /// transaction, so no change goes unlogged and no log names a change that did not happen).
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn write(
        &self,
        owner: StatePartition,
        namespace: &str,
        key: &str,
        write: StateWrite,
        ttl: StateTtl,
        max_keys: u64,
        guard: Guard,
        audit: Option<Audit>,
    ) -> Result<StateWriteOutcome, StoreError> {
        let mode = write.mode();
        let (value, hash) = match write {
            StateWrite::Value(v) => (Some(v), None),
            StateWrite::Hash(plain) => {
                // A `cas` that has already lost its race must not pay for a KDF. This unlocked
                // pre-read only short-circuits; the guard is re-checked under the lock below. Not
                // in a layer, whose entries are read only after `layer_alive` (issue #84).
                if let Guard::Expect(_) = guard
                    && owner.layer.is_none()
                {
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
        layer_alive(&txn, owner, ctx).await?;
        lock_owner(&txn, owner.scope, ctx).await?;

        let row = super::state_batch::write_in(
            &txn,
            super::state_batch::Upsert {
                owner,
                namespace,
                key,
                mode,
                value,
                hash,
                ttl,
                max_keys,
                guard,
            },
        )
        .await?;
        if let StateWriteOutcome::Written(version) = row {
            if let Some(a) = audit {
                let at = (mode, version);
                record(&txn, owner, namespace, key, a, Some(at)).await?;
            }
            txn.commit().await.map_err(db_err(ctx))?;
        }
        Ok(row)
    }
}
