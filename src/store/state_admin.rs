//! A person's view of the script state store (issue #81): listing a partition, reading one entry
//! with its metadata, and the edits — set, delete, re-time — each through the same locked write
//! path a script's `state_set` takes ([`StateStore::write`], `delete_with`), so the key limit,
//! the per-scope advisory lock and the fresh version (a running script's `state_cas` with the old
//! one fails) hold alike. Every edit writes its audit row (`state_changes`, m0024) in the write's
//! own transaction: who, the partition, namespace, key, operation, mode and new version — never
//! the value. An edit of a draft layer re-checks, under the lock, that its version is still
//! pending and still has the author the edit was authorized against
//! (`state_layers::layer_alive`): a layer decided or taken over meanwhile is
//! [`StoreError::NotFound`].

use chrono::{DateTime, FixedOffset, Utc};
use sea_orm::{ConnectionTrait, DatabaseTransaction, QueryResult, TransactionTrait};
use serde_json::Value;
use uuid::Uuid;

use crate::model::{
    StateChangeOp, StateDeleteOutcome, StateMode, StatePartition, StateRow, StateTtl, StateWrite,
    StateWriteOutcome,
};

use super::state::StateStore;
use super::state_batch::{Upsert, write_in};
use super::state_layers::layer_alive;
use super::state_sql::{
    EFFECTIVE, Guard, LIVE, TOMBSTONE, address, lock_owner, own_keys, parse_mode, stmt,
};
use super::{StoreError, db_err};

/// Who changed an entry and how — the part of its audit row the write path does not know.
#[derive(Debug, Clone, Copy)]
pub(super) struct Audit {
    pub actor: Option<Uuid>,
    pub op: StateChangeOp,
    /// A draft layer's author as authorized ([`StateEdit::layer_author`]).
    pub layer_author: Option<Uuid>,
}

/// The entry a person edits: who they are and where it lives.
#[derive(Debug, Clone, Copy)]
pub struct StateEdit<'a> {
    /// The person; `None` only for the CLI.
    pub actor: Option<Uuid>,
    pub part: StatePartition,
    pub namespace: &'a str,
    pub key: &'a str,
    /// In a draft layer: the author of its pending version the edit was authorized against
    /// (`None`: a CLI-authored draft). Re-checked under the write's lock, so a draft that
    /// changed hands meanwhile refuses the edit (issue #84). Ignored outside a layer.
    pub layer_author: Option<Uuid>,
}

impl StateEdit<'_> {
    fn audit(&self, op: StateChangeOp) -> Option<Audit> {
        Some(Audit {
            actor: self.actor,
            op,
            layer_author: self.layer_author,
        })
    }
}

/// Appends one audit row inside the write's transaction. `written` is the mode and new version
/// of a set or re-time; a deletion has neither.
pub(super) async fn record(
    txn: &DatabaseTransaction,
    part: StatePartition,
    namespace: &str,
    key: &str,
    audit: Audit,
    written: Option<(StateMode, i64)>,
) -> Result<(), StoreError> {
    txn.execute(stmt(
        "INSERT INTO state_changes \
            (actor_id, scope_kind, owner_id, layer, namespace, key, op, mode, version) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        vec![
            audit.actor.into(),
            part.scope.kind().as_db().into(),
            part.scope.owner_id().into(),
            part.layer.into(),
            namespace.into(),
            key.into(),
            audit.op.as_str().into(),
            written.map(|(m, _)| m.as_str()).into(),
            written.map(|(_, v)| v).into(),
        ],
    ))
    .await
    .map_err(db_err("state::record"))?;
    Ok(())
}

fn timestamp(r: &QueryResult, col: &str) -> Result<Option<DateTime<Utc>>, StoreError> {
    Ok(r.try_get::<Option<DateTime<FixedOffset>>>("", col)
        .map_err(db_err("state::row"))?
        .map(|t| t.with_timezone(&Utc)))
}

/// A row of [`EFFECTIVE`] or of the listing; `None` for a layer's tombstone. `with_value`:
/// whether the query selected `value` (a listing does not).
fn state_row(
    r: &QueryResult,
    part: StatePartition,
    with_value: bool,
) -> Result<Option<StateRow>, StoreError> {
    let ctx = "state::row";
    let mode: String = r.try_get("", "mode").map_err(db_err(ctx))?;
    if mode == TOMBSTONE {
        return Ok(None);
    }
    let mode = parse_mode(&mode)?;
    let value: Option<Value> = if with_value && mode == StateMode::Value {
        r.try_get("", "value").map_err(db_err(ctx))?
    } else {
        None
    };
    let layer: Option<Uuid> = r.try_get("", "layer").map_err(db_err(ctx))?;
    Ok(Some(StateRow {
        namespace: r.try_get("", "namespace").map_err(db_err(ctx))?,
        key: r.try_get("", "key").map_err(db_err(ctx))?,
        mode,
        value,
        version: r.try_get("", "version").map_err(db_err(ctx))?,
        expires_at: timestamp(r, "expires_at")?,
        updated_at: timestamp(r, "updated_at")?
            .ok_or_else(|| StoreError::Malformed("state row without updated_at".into()))?,
        inherited: part.layer.is_some() && layer.is_none(),
    }))
}

impl StateStore {
    /// Every live entry `part` sees, ordered by namespace and key, without values: a layer's own
    /// entries over the scope's it reads through (its tombstones hide them).
    pub async fn list(&self, part: StatePartition) -> Result<Vec<StateRow>, StoreError> {
        let rows = self
            .db
            .query_all(stmt(
                &format!(
                    "SELECT DISTINCT ON (namespace, key) \
                        namespace, key, mode, version, expires_at, updated_at, layer \
                     FROM state_entries \
                     WHERE owner_id IS NOT DISTINCT FROM $1 AND (layer IS NULL OR layer = $2) \
                       AND {LIVE} \
                     ORDER BY namespace, key, layer NULLS LAST"
                ),
                vec![part.scope.owner_id().into(), part.layer.into()],
            ))
            .await
            .map_err(db_err("state::list"))?;
        let mut out = Vec::with_capacity(rows.len());
        for r in &rows {
            out.extend(state_row(r, part, false)?);
        }
        Ok(out)
    }

    /// The live entry at `namespace`/`key` with its metadata; a `value` entry with its value.
    pub async fn row(
        &self,
        part: StatePartition,
        namespace: &str,
        key: &str,
    ) -> Result<Option<StateRow>, StoreError> {
        let row = self
            .db
            .query_one(stmt(
                &format!(
                    "SELECT namespace, key, mode, value, version, expires_at, updated_at, layer \
                     {EFFECTIVE}"
                ),
                address(part, namespace, key),
            ))
            .await
            .map_err(db_err("state::row"))?;
        match row {
            Some(r) => state_row(&r, part, true),
            None => Ok(None),
        }
    }

    /// The live keys `part` holds itself (what the key limit counts).
    pub async fn own_keys(&self, part: StatePartition) -> Result<u64, StoreError> {
        own_keys(&self.db, part).await
    }

    /// A person's write: `expected` makes it a compare-and-swap (`0`: only if absent).
    pub async fn set_by(
        &self,
        at: StateEdit<'_>,
        write: StateWrite,
        ttl: StateTtl,
        max_keys: u64,
        expected: Option<i64>,
    ) -> Result<StateWriteOutcome, StoreError> {
        let guard = expected.map_or(Guard::Always, Guard::Expect);
        let audit = at.audit(StateChangeOp::Set);
        self.write(
            at.part,
            at.namespace,
            at.key,
            write,
            ttl,
            max_keys,
            guard,
            audit,
        )
        .await
    }

    /// A person's deletion; only a removed live entry is logged (and in a draft layer only then
    /// is a tombstone written). `expected` makes it a compare-and-delete.
    pub async fn delete_by(
        &self,
        at: StateEdit<'_>,
        expected: Option<i64>,
    ) -> Result<StateDeleteOutcome, StoreError> {
        let audit = at.audit(StateChangeOp::Delete);
        self.delete_with(at.part, at.namespace, at.key, audit, expected)
            .await
    }

    /// A person's new expiry for the live entry, keeping its mode and value (a `hash` entry its
    /// hash — re-timing never needs the plaintext) under a fresh version. In a draft layer an
    /// entry read through is copied into the layer, a new key of the layer under `max_keys`.
    /// `None`: no live entry.
    pub async fn retime_by(
        &self,
        at: StateEdit<'_>,
        ttl_ms: Option<i64>,
        max_keys: u64,
        expected: Option<i64>,
    ) -> Result<Option<StateWriteOutcome>, StoreError> {
        let ctx = "state::retime";
        let part = at.part;
        let txn = self.db.begin().await.map_err(db_err(ctx))?;
        lock_owner(&txn, part.scope, ctx).await?;
        layer_alive(&txn, part, at.layer_author, ctx).await?;
        let Some(r) = txn
            .query_one(stmt(
                &format!("SELECT mode, value, hash, version {EFFECTIVE}"),
                address(part, at.namespace, at.key),
            ))
            .await
            .map_err(db_err(ctx))?
        else {
            return Ok(None);
        };
        let mode: String = r.try_get("", "mode").map_err(db_err(ctx))?;
        if mode == TOMBSTONE {
            return Ok(None);
        }
        let mode = parse_mode(&mode)?;
        let version: i64 = r.try_get("", "version").map_err(db_err(ctx))?;
        let out = write_in(
            &txn,
            Upsert {
                owner: part,
                namespace: at.namespace,
                key: at.key,
                mode,
                value: r.try_get("", "value").map_err(db_err(ctx))?,
                hash: r.try_get("", "hash").map_err(db_err(ctx))?,
                ttl: StateTtl::Set(ttl_ms),
                max_keys,
                guard: Guard::Expect(expected.unwrap_or(version)),
            },
        )
        .await?;
        if let StateWriteOutcome::Written(new) = out {
            if let Some(a) = at.audit(StateChangeOp::Ttl) {
                record(&txn, part, at.namespace, at.key, a, Some((mode, new))).await?;
            }
            txn.commit().await.map_err(db_err(ctx))?;
        }
        Ok(Some(out))
    }

    /// Deletes audit rows of human state changes older than `before`; the retention sweep.
    pub async fn purge_changes(&self, before: DateTime<Utc>) -> Result<u64, StoreError> {
        let res = self
            .db
            .execute(stmt(
                "DELETE FROM state_changes WHERE at < $1",
                vec![before.into()],
            ))
            .await
            .map_err(db_err("state::purge_changes"))?;
        Ok(res.rows_affected())
    }
}
