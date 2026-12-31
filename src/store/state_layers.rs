//! Draft layers of the state store (issue #81): which pending versions have one, how many keys
//! each holds, and — for every read and write of one — whether the layer still exists and still
//! belongs to the author the operation was authorized for (issue #84).

use std::collections::BTreeMap;
use std::str::FromStr;

use sea_orm::{ConnectionTrait, DatabaseTransaction, QueryResult, Statement, TransactionTrait};
use uuid::Uuid;

use crate::model::{ObjectKind, StateLayer, StatePartition};

use super::state::StateStore;
use super::state_sql::{LIVE, stmt};
use super::{StoreError, db_err, parse_slug};

/// Every operation on a draft layer — a draft run's `state_*` and `$SY_STATE` batch, a person's
/// `/api/state` read or edit — goes on only while its version is pending and still has the author
/// the operation was authorized for ([`crate::model::DraftLayer::author`], issue #84), checked
/// inside the operation's transaction. `FOR SHARE` holds the version row until it commits, so a
/// decision's `UPDATE versions` (`VersionStore::close`) or a new author's edit of the draft
/// (`VersionStore::update_pending`) waits for it and then deletes the layer with the write in it;
/// one that updated the row first makes this wait, re-read the row as no longer pending or
/// another's and refuse ([`StoreError::NotFound`]) — nothing outlives its layer or lands in (or is
/// read from) someone else's. The scope's partition (no layer) always exists.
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
    let Some(layer) = part.layer else {
        return Ok(());
    };
    let row = txn
        .query_one(stmt(
            "SELECT 1 AS one FROM versions \
             WHERE id = $1 AND status = 'pending' AND author_id IS NOT DISTINCT FROM $2 \
             FOR SHARE",
            vec![layer.version.into(), layer.author.into()],
        ))
        .await
        .map_err(db_err(ctx))?;
    row.map(|_| ()).ok_or(StoreError::NotFound)
}

impl StateStore {
    /// One read of `part`. In a draft layer it runs after [`layer_alive`] in one transaction: the
    /// version row's lock keeps a takeover's emptying of the layer out until the read is done.
    pub(super) async fn read_one(
        &self,
        part: StatePartition,
        query: Statement,
        ctx: &'static str,
    ) -> Result<Option<QueryResult>, StoreError> {
        if part.layer.is_none() {
            return self.db.query_one(query).await.map_err(db_err(ctx));
        }
        let txn = self.db.begin().await.map_err(db_err(ctx))?;
        layer_alive(&txn, part, ctx).await?;
        let row = txn.query_one(query).await.map_err(db_err(ctx))?;
        txn.commit().await.map_err(db_err(ctx))?;
        Ok(row)
    }

    /// [`Self::read_one`] for a query of many rows.
    pub(super) async fn read_all(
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
