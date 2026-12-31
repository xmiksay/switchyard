//! Draft layers of the state store (issue #81): which pending versions have one, how many keys
//! each holds, and — for every read and write of one — whether the layer still exists and still
//! belongs to the author the operation was authorized for (issue #84); the reads of a partition
//! that go through that check, a `hash` write's pre-check before its KDF, and the deletion of
//! whole layers — by a decision, a takeover or the author's deletion (issue #85).

use std::collections::BTreeMap;
use std::str::FromStr;

use sea_orm::{ConnectionTrait, DatabaseTransaction, QueryResult, Statement, TransactionTrait};
use uuid::Uuid;

use crate::model::{
    DraftLayer, ObjectKind, StateEntry, StateLayer, StatePartition, StateWriteOutcome,
};

use super::state::StateStore;
use super::state_sql::{Guard, LIVE, entry_from_row, version_of};
use super::stmt;
use super::{StoreError, db_err, parse_slug};

/// The liveness predicate of a layer: `$1` its version, `$2` the author it was authorized for.
const ALIVE: &str = "SELECT 1 AS one FROM versions \
     WHERE id = $1 AND status = 'pending' AND author_id IS NOT DISTINCT FROM $2";

/// Every operation on a draft layer — a draft run's `state_*` and `$SY_STATE` batch, a person's
/// `/api/state` read or edit — goes on only while its version is pending and still has the author
/// the operation was authorized for ([`crate::model::DraftLayer::author`], issue #84), checked
/// inside the operation's transaction. `FOR SHARE` holds the version row until it commits, so a
/// decision's `UPDATE versions` (`VersionStore::close`), a withdrawal's `DELETE` (whose
/// `ON DELETE CASCADE` takes the layer), a new author's edit of the draft
/// (`VersionStore::update_pending`) or the author's deletion ([`drop_layers_of_author`]) waits
/// for it and then deletes the layer with the write in it;
/// one that updated the row first makes this wait, re-read the row as no longer pending or
/// another's and refuse ([`StoreError::DraftLayerGone`]) — nothing outlives its layer or lands in
/// (or is read from) someone else's. The scope's partition (no layer) always exists.
///
/// Lock order: an operation takes this row lock **first**, then (a write) the per-scope advisory
/// lock, then touches the layer's entries; a decision or a takeover locks the version row (its
/// `UPDATE`, `FOR NO KEY UPDATE`) before it deletes the entries and never takes the state advisory
/// lock. Both reach a layer's entries only through its version row, so no cycle can form; and a
/// write waiting here for a long proposal holds no advisory lock, so the space's other state
/// writes never queue behind it. The entries' foreign key takes `FOR KEY SHARE` on the same row,
/// which this transaction's `FOR SHARE` already covers.
pub(super) async fn layer_alive(
    txn: &DatabaseTransaction,
    part: StatePartition,
    ctx: &'static str,
) -> Result<(), StoreError> {
    draft_alive(txn, part.layer, ctx).await
}

/// [`layer_alive`] of any draft layer — an agent's memory layer (issue #65) is one too, with the
/// same lock order: this row lock first, then the memory's advisory lock.
pub(super) async fn draft_alive(
    txn: &DatabaseTransaction,
    layer: Option<DraftLayer>,
    ctx: &'static str,
) -> Result<(), StoreError> {
    let Some(layer) = layer else {
        return Ok(());
    };
    let row = txn
        .query_one(stmt(
            &format!("{ALIVE} FOR SHARE"),
            vec![layer.version.into(), layer.author.into()],
        ))
        .await
        .map_err(db_err(ctx))?;
    row.map(|_| ()).ok_or(StoreError::DraftLayerGone)
}

/// Deletes every draft layer of versions `ids` — the state entries and tombstones draft runs and
/// people wrote there, and the agent memory files and changes draft runs wrote (issue #65). Not
/// audited in `state_changes`, which records a person's edit of one entry; a layer goes as a
/// whole, as it does with its version's decision. The caller has updated or locked each version
/// row first ([`layer_alive`] on lock order).
pub(super) async fn drop_layers(
    db: &impl ConnectionTrait,
    ids: &[Uuid],
    ctx: &'static str,
) -> Result<(), StoreError> {
    if ids.is_empty() {
        return Ok(());
    }
    // One statement for the whole set; `IN` with a placeholder per id (no array binding).
    let marks: Vec<String> = (1..=ids.len()).map(|i| format!("${i}")).collect();
    for table in [
        "state_entries",
        "agent_memory_files",
        "agent_memory_changes",
    ] {
        db.execute(Statement::from_sql_and_values(
            db.get_database_backend(),
            format!("DELETE FROM {table} WHERE layer IN ({})", marks.join(", ")),
            ids.iter().map(|id| (*id).into()),
        ))
        .await
        .map_err(db_err(ctx))?;
    }
    Ok(())
}

/// Deletes the draft layers of every pending version `user` authored, in `txn` — called before
/// the user's row goes, whose `ON DELETE SET NULL` would leave those versions authorless with
/// the layers still full: a later authorless edit (a CLI proposal) keeps the author `NULL`, so
/// `VersionStore::update_pending` would see no change and hand the deleted user's state on.
///
/// The caller holds the drafts lock (`version::lock_drafts`, taken first as a proposal or a
/// decision does), so no proposal moves a draft to `user` after the versions are read here. This
/// locks those versions (`FOR NO KEY UPDATE`, the lock order of [`layer_alive`]) and only then,
/// in a second statement, deletes their entries: under READ COMMITTED that statement's snapshot
/// is taken after the locks are granted, so it sees every entry a draft run holding `FOR SHARE`
/// committed while this waited. One statement (a locking CTE) would delete from its start
/// snapshot and leave those entries behind.
pub(super) async fn drop_layers_of_author(
    txn: &DatabaseTransaction,
    user: Uuid,
    ctx: &'static str,
) -> Result<(), StoreError> {
    let rows = txn
        .query_all(stmt(
            "SELECT id FROM versions WHERE author_id = $1 AND status = 'pending' \
             ORDER BY id FOR NO KEY UPDATE",
            vec![user.into()],
        ))
        .await
        .map_err(db_err(ctx))?;
    let ids = rows
        .iter()
        .map(|r| r.try_get::<Uuid>("", "id"))
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err(ctx))?;
    drop_layers(txn, &ids, ctx).await
}

impl StateStore {
    /// One read query of `part`. In a draft layer it runs after
    /// [`layer_alive`] in one transaction: the version row's lock keeps a decision's or a
    /// takeover's emptying of the layer out until the read is done. One statement, so the rows
    /// it returns are one snapshot.
    pub(super) async fn read(
        &self,
        part: StatePartition,
        query: Statement,
        ctx: &'static str,
    ) -> Result<Vec<QueryResult>, StoreError> {
        if part.layer.is_none() {
            return self.db.query_all(query).await.map_err(db_err(ctx));
        }
        let txn = self.db.begin().await.map_err(db_err(ctx))?;
        layer_alive(&txn, part, ctx).await?;
        let rows = txn.query_all(query).await.map_err(db_err(ctx))?;
        txn.commit().await.map_err(db_err(ctx))?;
        Ok(rows)
    }

    /// [`StateStore::read`] of a query returning at most one row.
    pub(super) async fn read_one(
        &self,
        part: StatePartition,
        query: Statement,
        ctx: &'static str,
    ) -> Result<Option<QueryResult>, StoreError> {
        Ok(self.read(part, query, ctx).await?.into_iter().next())
    }

    /// The live entries of `keys` in `part` — a command's `state.read` — in one statement, so
    /// one snapshot across every key (and in a layer, after [`layer_alive`]). A key absent, or
    /// hidden by the layer's tombstone, is missing from the map.
    ///
    /// The layer-over-scope rule must match [`super::state_sql::EFFECTIVE`] (layer row first,
    /// then the scope's): stated again here because that fragment is one key's `LIMIT 1`, while
    /// this picks per key with `DISTINCT ON` over a key list.
    pub async fn get_many(
        &self,
        part: impl Into<StatePartition>,
        keys: &[(&str, &str)],
    ) -> Result<BTreeMap<(String, String), StateEntry>, StoreError> {
        let ctx = "state::get_many";
        let part = part.into();
        if keys.is_empty() {
            return Ok(BTreeMap::new());
        }
        let mut values: Vec<sea_orm::Value> =
            vec![part.scope.owner_id().into(), part.layer_id().into()];
        let mut pairs = Vec::with_capacity(keys.len());
        for (namespace, key) in keys {
            pairs.push(format!("(${}, ${})", values.len() + 1, values.len() + 2));
            values.push((*namespace).into());
            values.push((*key).into());
        }
        let query = stmt(
            &format!(
                "SELECT DISTINCT ON (namespace, key) namespace, key, mode, value, version \
                 FROM state_entries \
                 WHERE owner_id IS NOT DISTINCT FROM $1 AND (layer = $2 OR layer IS NULL) \
                   AND {LIVE} AND (namespace, key) IN ({}) \
                 ORDER BY namespace, key, layer NULLS LAST",
                pairs.join(", ")
            ),
            values,
        );
        let mut out = BTreeMap::new();
        for r in &self.read(part, query, ctx).await? {
            let namespace: String = r.try_get("", "namespace").map_err(db_err(ctx))?;
            let key: String = r.try_get("", "key").map_err(db_err(ctx))?;
            if let Some(entry) = entry_from_row(r)? {
                out.insert((namespace, key), entry);
            }
        }
        Ok(out)
    }

    /// A `hash` write's unlocked pre-check, before it pays for the KDF: in a draft layer
    /// [`StoreError::DraftLayerGone`] for a layer that is no longer the write's, elsewhere
    /// `VersionMismatch` for a `cas` that has already lost its race. Both are only short-circuits
    /// — the write re-checks them under its locks.
    pub(super) async fn before_hashing(
        &self,
        part: StatePartition,
        namespace: &str,
        key: &str,
        guard: Guard,
    ) -> Result<Option<StateWriteOutcome>, StoreError> {
        let ctx = "state::before_hashing";
        if let Some(layer) = part.layer {
            // Only the alive check, no `cas` pre-read: unlocked, a takeover committing between
            // the two reads would let this read the new author's entry (#84). The write's
            // [`layer_alive`] and guard under its locks stay authoritative.
            let alive = self
                .db
                .query_one(stmt(ALIVE, vec![layer.version.into(), layer.author.into()]))
                .await
                .map_err(db_err(ctx))?;
            return alive.map(|_| None).ok_or(StoreError::DraftLayerGone);
        }
        if let Guard::Expect(_) = guard {
            let (version, live) = version_of(&self.db, part, namespace, key).await?;
            if !guard.allows(version, live) {
                return Ok(Some(StateWriteOutcome::VersionMismatch));
            }
        }
        Ok(None)
    }

    /// Every draft layer that holds a row, with its live keys (a layer of tombstones only: `0`).
    pub async fn layers(&self) -> Result<BTreeMap<Uuid, u64>, StoreError> {
        let ctx = "state::layers";
        let rows = self
            .db
            .query_all(stmt(
                &format!(
                    "SELECT layer, count(*) FILTER (WHERE mode <> 'tombstone' AND {LIVE}) AS n \
                     FROM state_entries WHERE layer IS NOT NULL GROUP BY layer"
                ),
                vec![],
            ))
            .await
            .map_err(db_err(ctx))?;
        let mut out = BTreeMap::new();
        for r in rows {
            let layer: Uuid = r.try_get("", "layer").map_err(db_err(ctx))?;
            let n: i64 = r.try_get("", "n").map_err(db_err(ctx))?;
            out.insert(layer, u64::try_from(n).unwrap_or(0));
        }
        Ok(out)
    }

    /// Every pending version — the layers a person may pick — ordered by kind and slug.
    pub async fn pending_layers(&self) -> Result<Vec<StateLayer>, StoreError> {
        let ctx = "state::pending_layers";
        let rows = self
            .db
            .query_all(stmt(
                "SELECT id, kind, slug, author_id FROM versions WHERE status = 'pending' \
                 ORDER BY kind, slug",
                vec![],
            ))
            .await
            .map_err(db_err(ctx))?;
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let kind: String = r.try_get("", "kind").map_err(db_err(ctx))?;
            let slug: String = r.try_get("", "slug").map_err(db_err(ctx))?;
            out.push(StateLayer {
                version_id: r.try_get("", "id").map_err(db_err(ctx))?,
                kind: ObjectKind::from_str(&kind).map_err(StoreError::Malformed)?,
                slug: parse_slug(&slug)?,
                author: r.try_get("", "author_id").map_err(db_err(ctx))?,
            });
        }
        Ok(out)
    }
}
