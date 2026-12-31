//! Draft layers of the state store as a person sees them (issue #81): which pending versions
//! have one, how many keys each holds, and — for a person's edit — whether the layer still
//! exists when the write lands.

use std::collections::BTreeMap;
use std::str::FromStr;

use sea_orm::{ConnectionTrait, DatabaseTransaction};
use uuid::Uuid;

use crate::model::{ObjectKind, StateLayer, StatePartition};

use super::state::StateStore;
use super::state_sql::{LIVE, stmt};
use super::{StoreError, db_err, parse_slug};

/// A person's edit of a draft layer goes on only while its version is pending and still has the
/// author the edit was authorized against (`author`, issue #84), checked inside the edit's
/// transaction. `FOR SHARE` holds the version row until the edit commits, so a decision's
/// `UPDATE versions` (`VersionStore::close`) or a new author's edit of the draft
/// (`VersionStore::update_pending`) waits for it and then deletes the layer with the edit in it;
/// one that updated the row first makes this wait, re-read the row as no longer pending or
/// another's and refuse ([`StoreError::NotFound`]) — the edit never outlives its layer or lands
/// in someone else's. The scope's partition (no layer) always exists.
pub(super) async fn layer_alive(
    txn: &DatabaseTransaction,
    part: StatePartition,
    author: Option<Uuid>,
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
            vec![layer.into(), author.into()],
        ))
        .await
        .map_err(db_err(ctx))?;
    row.map(|_| ()).ok_or(StoreError::NotFound)
}

impl StateStore {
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
