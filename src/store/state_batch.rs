//! The state store's write core and its batch (roadmap Fáze 7): [`write_in`] is one guarded
//! upsert inside a transaction that already holds the per-scope lock (`StateStore::set`/`cas`
//! and the batch share it); [`StateStore::apply_batch`] applies a command's `$SY_STATE` writes —
//! all or nothing, in one transaction under the lock, each key whose value the run read checked
//! against the version it read (CAS), so a run that raced another writer changes nothing — and, in
//! a draft layer, only while the layer is still the run's (`state_layers::layer_alive`).

use chrono::{DateTime, FixedOffset};
use sea_orm::{ConnectionTrait, DatabaseTransaction, TransactionTrait};
use serde_json::Value;

use crate::model::{StateMode, StatePartition, StateTtl, StateWriteOutcome};

use super::state::StateStore;
use super::state_layers::layer_alive;
use super::state_sql::{
    EFFECTIVE, Guard, TOMBSTONE, address, lock_owner, own_keys, parse_mode, version_of,
};
use super::stmt;
use super::{StoreError, db_err};

pub(super) struct Upsert<'a> {
    pub owner: StatePartition,
    pub namespace: &'a str,
    pub key: &'a str,
    pub mode: StateMode,
    pub value: Option<Value>,
    pub hash: Option<String>,
    pub ttl: StateTtl,
    pub max_keys: u64,
    pub guard: Guard,
}

/// What a write needs to know of the entry `p` sees at the address, read once under the
/// caller's lock.
struct Seen {
    /// Its version; `0` when there is none.
    version: i64,
    /// A live entry is there (a layer's tombstone is none).
    live: bool,
    /// The live entry is a row of `p`'s own — in a draft layer, not the scope's read through.
    own: bool,
    /// Its expiry — what [`StateTtl::Keep`] keeps.
    expires_at: Option<DateTime<FixedOffset>>,
}

async fn seen(
    txn: &DatabaseTransaction,
    p: StatePartition,
    namespace: &str,
    key: &str,
) -> Result<Seen, StoreError> {
    let ctx = "state::write";
    let row = txn
        .query_one(stmt(
            &format!("SELECT mode, version, layer, expires_at {EFFECTIVE}"),
            address(p, namespace, key),
        ))
        .await
        .map_err(db_err(ctx))?;
    let Some(r) = row else {
        return Ok(Seen {
            version: 0,
            live: false,
            own: false,
            expires_at: None,
        });
    };
    let mode: String = r.try_get("", "mode").map_err(db_err(ctx))?;
    let live = mode != TOMBSTONE;
    if live {
        // A malformed mode fails here, as it did when the version was read through `version_of`.
        parse_mode(&mode)?;
    }
    let layer: Option<uuid::Uuid> = r.try_get("", "layer").map_err(db_err(ctx))?;
    Ok(Seen {
        version: if live {
            r.try_get("", "version").map_err(db_err(ctx))?
        } else {
            0
        },
        live,
        own: live && (p.layer.is_none() || layer.is_some()),
        expires_at: r.try_get("", "expires_at").map_err(db_err(ctx))?,
    })
}

/// One guarded upsert; the caller holds the lock and commits.
pub(super) async fn write_in(
    txn: &DatabaseTransaction,
    u: Upsert<'_>,
) -> Result<StateWriteOutcome, StoreError> {
    let ctx = "state::write";
    let owner = u.owner;
    let at = seen(txn, owner, u.namespace, u.key).await?;
    if !u.guard.allows(at.version, at.live) {
        return Ok(StateWriteOutcome::VersionMismatch);
    }
    // A layer copying a read-through entry into itself creates a key of its own.
    if !at.own && own_keys(txn, owner).await? >= u.max_keys {
        return Ok(StateWriteOutcome::KeyLimit);
    }
    let (ttl_ms, kept) = match u.ttl {
        StateTtl::Set(ttl) => (ttl, None),
        StateTtl::Keep => (None, at.expires_at.filter(|_| at.live)),
    };
    let row = txn
        .query_one(stmt(
            "INSERT INTO state_entries \
                (scope_kind, owner_id, namespace, key, mode, value, hash, version, expires_at, \
                 layer) \
             VALUES ($8, $1, $2, $3, $4, $5, $6, nextval('state_entry_version'), \
                     CASE WHEN $7::bigint IS NULL THEN $10::timestamptz \
                          ELSE now() + ($7::bigint * interval '1 millisecond') END, $9) \
             ON CONFLICT ON CONSTRAINT ux_state_entries_address DO UPDATE SET \
                mode = EXCLUDED.mode, value = EXCLUDED.value, hash = EXCLUDED.hash, \
                version = EXCLUDED.version, expires_at = EXCLUDED.expires_at, updated_at = now() \
             RETURNING version",
            vec![
                owner.scope.owner_id().into(),
                u.namespace.into(),
                u.key.into(),
                u.mode.as_str().into(),
                u.value.into(),
                u.hash.into(),
                ttl_ms.into(),
                owner.scope.kind().as_db().into(),
                owner.layer_id().into(),
                kept.into(),
            ],
        ))
        .await
        .map_err(db_err(ctx))?
        .ok_or_else(|| StoreError::Internal("state upsert returned no row".into()))?;
    let version: i64 = row.try_get("", "version").map_err(db_err(ctx))?;
    Ok(StateWriteOutcome::Written(version))
}

/// One write of a batch: `value` `None` deletes; `expect` is the version the run read (`0`: it
/// read no entry), `None` when it did not read the key.
#[derive(Debug, Clone, PartialEq)]
pub struct BatchWrite {
    pub namespace: String,
    pub key: String,
    pub value: Option<Value>,
    pub expect: Option<i64>,
}

/// How a batch ended. Anything but `Applied` wrote nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatchOutcome {
    Applied,
    /// `ns/key` changed since the run read it.
    Conflict(String),
    KeyLimit,
}

impl StateStore {
    pub async fn apply_batch(
        &self,
        part: StatePartition,
        writes: &[BatchWrite],
        max_keys: u64,
    ) -> Result<BatchOutcome, StoreError> {
        let ctx = "state::apply_batch";
        let txn = self.db.begin().await.map_err(db_err(ctx))?;
        // A draft command's layer may have been decided or taken over while it ran (issue #84).
        layer_alive(&txn, part, ctx).await?;
        lock_owner(&txn, part.scope, ctx).await?;
        for w in writes {
            let full = format!("{}/{}", w.namespace, w.key);
            // A write checks its own guard on the one read `write_in` makes; a delete reads here.
            let guard = w.expect.map_or(Guard::Always, Guard::Expect);
            match &w.value {
                Some(v) => {
                    let out = write_in(
                        &txn,
                        Upsert {
                            owner: part,
                            namespace: &w.namespace,
                            key: &w.key,
                            mode: StateMode::Value,
                            value: Some(v.clone()),
                            hash: None,
                            ttl: StateTtl::Set(None),
                            max_keys,
                            guard,
                        },
                    )
                    .await?;
                    match out {
                        StateWriteOutcome::Written(_) => {}
                        StateWriteOutcome::KeyLimit => return Ok(BatchOutcome::KeyLimit),
                        StateWriteOutcome::VersionMismatch => {
                            return Ok(BatchOutcome::Conflict(full));
                        }
                    }
                }
                None => {
                    if let Some(expect) = w.expect {
                        let (version, live) = version_of(&txn, part, &w.namespace, &w.key).await?;
                        if !Guard::Expect(expect).allows(version, live) {
                            return Ok(BatchOutcome::Conflict(full));
                        }
                    }
                    delete_in(&txn, part, &w.namespace, &w.key).await?;
                }
            }
        }
        txn.commit().await.map_err(db_err(ctx))?;
        Ok(BatchOutcome::Applied)
    }
}

async fn delete_in(
    txn: &DatabaseTransaction,
    part: StatePartition,
    namespace: &str,
    key: &str,
) -> Result<(), StoreError> {
    let ctx = "state::apply_batch";
    if part.layer.is_some() {
        let mut v = address(part, namespace, key);
        v.push(part.scope.kind().as_db().into());
        txn.execute(stmt(
            "INSERT INTO state_entries \
                (scope_kind, owner_id, namespace, key, mode, version, layer) \
             VALUES ($5, $1, $2, $3, 'tombstone', nextval('state_entry_version'), $4) \
             ON CONFLICT ON CONSTRAINT ux_state_entries_address DO UPDATE SET \
                mode = 'tombstone', value = NULL, hash = NULL, version = EXCLUDED.version, \
                expires_at = NULL, updated_at = now()",
            v,
        ))
        .await
        .map_err(db_err(ctx))?;
        return Ok(());
    }
    txn.execute(stmt(
        "DELETE FROM state_entries WHERE owner_id IS NOT DISTINCT FROM $1 AND namespace = $2 \
         AND key = $3 AND layer IS NULL",
        vec![part.scope.owner_id().into(), namespace.into(), key.into()],
    ))
    .await
    .map_err(db_err(ctx))?;
    Ok(())
}
