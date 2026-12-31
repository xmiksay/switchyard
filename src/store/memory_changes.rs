//! The log of an agent's memory changes (issue #65): every write of a run or a person is a row,
//! unread until someone who may write the agent's memory acknowledges it (once for everybody:
//! who and when is stored). A draft layer's changes are never unread — they go with the layer.
//! Acknowledged rows go with `SY_RETENTION_DAYS`; unread ones stay.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use sea_orm::{ConnectionTrait, QueryResult, TransactionTrait};
use uuid::Uuid;

use crate::model::{
    MemoryAckScope, MemoryAuthor, MemoryChange, MemoryChangeKind, MemoryChangeQuery,
    MemoryConflict, MemoryUnread, MemoryView, Scope,
};

use super::advisory::xact_lock;
use super::memory::MemoryStore;
use super::memory_sql::LOCK_CLASS;
use super::stmt;
use super::{StoreError, db_err, parse_slug};

/// The listed columns, with the texts when `texts`; `hide` the bind mark of whether to blank a
/// `before` read through to the live file (`before_live`), for a reader of the draft layer alone.
fn cols(hide: &str, texts: bool) -> String {
    let texts = if texts {
        format!(
            ", CASE WHEN {hide} AND before_live THEN NULL ELSE before END AS before_text, after"
        )
    } else {
        String::new()
    };
    format!(
        "id, at, file, kind, version, base_version, run_id, user_id, \
         CASE WHEN {hide} AND before_live THEN NULL ELSE h1_before END AS h1_before, \
         h1_after, acknowledged_by, acknowledged_at, layer{texts}"
    )
}

/// `$1` agent, `$2` owner, `$3` layer (NULL: the live log).
const OF_VIEW: &str = "agent_slug = $1 AND owner_id IS NOT DISTINCT FROM $2 \
     AND layer IS NOT DISTINCT FROM $3";

fn change_from_row(
    r: &QueryResult,
    full: bool,
    ctx: &'static str,
) -> Result<MemoryChange, StoreError> {
    let kind: String = r.try_get("", "kind").map_err(db_err(ctx))?;
    let run: Option<Uuid> = r.try_get("", "run_id").map_err(db_err(ctx))?;
    let user: Option<Uuid> = r.try_get("", "user_id").map_err(db_err(ctx))?;
    let by = match (run, user) {
        (Some(r), _) => MemoryAuthor::Run(r),
        (None, Some(u)) => MemoryAuthor::User(u),
        (None, None) => return Err(StoreError::Malformed("memory change without author".into())),
    };
    let text = |col: &str| -> Result<Option<String>, StoreError> {
        if full {
            r.try_get("", col).map_err(db_err(ctx))
        } else {
            Ok(None)
        }
    };
    Ok(MemoryChange {
        id: r.try_get("", "id").map_err(db_err(ctx))?,
        at: r.try_get("", "at").map_err(db_err(ctx))?,
        file: r.try_get("", "file").map_err(db_err(ctx))?,
        kind: MemoryChangeKind::parse(&kind)
            .ok_or_else(|| StoreError::Malformed(format!("memory change kind {kind:?}")))?,
        version: r.try_get("", "version").map_err(db_err(ctx))?,
        base_version: r.try_get("", "base_version").map_err(db_err(ctx))?,
        by,
        h1_before: r.try_get("", "h1_before").map_err(db_err(ctx))?,
        h1_after: r.try_get("", "h1_after").map_err(db_err(ctx))?,
        before: text("before_text")?,
        after: text("after")?,
        acknowledged_by: r.try_get("", "acknowledged_by").map_err(db_err(ctx))?,
        acknowledged_at: r.try_get("", "acknowledged_at").map_err(db_err(ctx))?,
        layer: r.try_get("", "layer").map_err(db_err(ctx))?,
    })
}

fn view_values(v: &MemoryView) -> Vec<sea_orm::Value> {
    super::memory_sql::view_values(v)
}

impl MemoryStore {
    /// One page of the view's log as `q` filters, sorts and cuts it, without the texts, and how
    /// many changes match.
    pub async fn changes_page(
        &self,
        view: &MemoryView,
        q: &MemoryChangeQuery,
    ) -> Result<(Vec<MemoryChange>, u64), StoreError> {
        let ctx = "memory::changes_page";
        let mut values = view_values(view);
        values.push(q.hide_live_before.into());
        let cols = cols("$4", false);
        let mut conds = vec!["true".to_owned()];
        let bind = |values: &mut Vec<sea_orm::Value>, v: sea_orm::Value| {
            values.push(v);
            format!("${}", values.len())
        };
        if !q.kinds.is_empty() {
            let marks: Vec<String> = q
                .kinds
                .iter()
                .map(|k| bind(&mut values, k.as_str().into()))
                .collect();
            conds.push(format!("kind IN ({})", marks.join(", ")));
        }
        // One rule with `unread_count`: a draft layer's changes are never unread.
        match q.unread {
            Some(true) => conds.push("acknowledged_at IS NULL AND layer IS NULL".to_owned()),
            Some(false) => {
                conds.push("(acknowledged_at IS NOT NULL OR layer IS NOT NULL)".to_owned())
            }
            None => {}
        }
        for term in &q.terms {
            let n = bind(&mut values, term.as_str().into());
            conds.push(format!(
                "(strpos(lower(file), {n}) > 0 \
                 OR strpos(lower(coalesce(h1_before, '')), {n}) > 0 \
                 OR strpos(lower(coalesce(h1_after, '')), {n}) > 0)"
            ));
        }
        let dir = if q.ascending { "ASC" } else { "DESC" };
        // Ids grow with time; a file's ties by id ascending, as the list contract's.
        let order = if q.by_file {
            format!("file {dir}, id ASC")
        } else {
            format!("id {dir}")
        };
        let limit = bind(
            &mut values,
            i64::try_from(q.limit).unwrap_or(i64::MAX).into(),
        );
        let offset = bind(
            &mut values,
            i64::try_from(q.offset).unwrap_or(i64::MAX).into(),
        );
        // One row even past the end: the total, with the page's columns NULL.
        let sql = format!(
            "WITH m AS (SELECT * FROM (SELECT {cols} FROM agent_memory_changes WHERE {OF_VIEW}) v \
                        WHERE {}) \
             SELECT t.total, p.* FROM (SELECT count(*) AS total FROM m) t \
             LEFT JOIN LATERAL (SELECT * FROM m ORDER BY {order} LIMIT {limit} OFFSET {offset}) p \
             ON true ORDER BY {order}",
            conds.join(" AND ")
        );
        let rows = self.read(view, stmt(&sql, values), ctx).await?;
        let mut total = 0;
        let mut out = Vec::with_capacity(rows.len());
        for r in &rows {
            let n: i64 = r.try_get("", "total").map_err(db_err(ctx))?;
            total = u64::try_from(n).unwrap_or(0);
            let id: Option<i64> = r.try_get("", "id").map_err(db_err(ctx))?;
            if id.is_some() {
                out.push(change_from_row(r, false, ctx)?);
            }
        }
        Ok((out, total))
    }

    /// One change of the view's log, with both texts; `hide_live_before` blanks a `before` read
    /// through to the live file.
    pub async fn change(
        &self,
        view: &MemoryView,
        id: i64,
        hide_live_before: bool,
    ) -> Result<Option<MemoryChange>, StoreError> {
        let ctx = "memory::change";
        let mut values = view_values(view);
        values.push(hide_live_before.into());
        values.push(id.into());
        let q = stmt(
            &format!(
                "SELECT {} FROM agent_memory_changes WHERE {OF_VIEW} AND id = $5",
                cols("$4", true)
            ),
            values,
        );
        let rows = self.read(view, q, ctx).await?;
        rows.first()
            .map(|r| change_from_row(r, true, ctx))
            .transpose()
    }

    /// Marks the agent's unread live changes `which` read by `user`; how many it marked (one
    /// read already counts nothing).
    pub async fn ack(
        &self,
        scope: Scope,
        agent: &crate::model::Slug,
        which: &MemoryAckScope,
        user: Uuid,
    ) -> Result<u64, StoreError> {
        let ctx = "memory::ack";
        let mut values: Vec<sea_orm::Value> =
            vec![agent.as_str().into(), scope.owner_id().into(), user.into()];
        let pick = match which {
            MemoryAckScope::Ids(ids) if ids.is_empty() => return Ok(0),
            MemoryAckScope::Ids(ids) => {
                let marks: Vec<String> = ids
                    .iter()
                    .map(|id| {
                        values.push((*id).into());
                        format!("${}", values.len())
                    })
                    .collect();
                format!("id IN ({})", marks.join(", "))
            }
            MemoryAckScope::Through(id) => {
                values.push((*id).into());
                "id <= $4".to_owned()
            }
        };
        let done = self
            .db
            .execute(stmt(
                &format!(
                    "UPDATE agent_memory_changes SET acknowledged_by = $3, acknowledged_at = now() \
                     WHERE agent_slug = $1 AND owner_id IS NOT DISTINCT FROM $2 \
                       AND layer IS NULL AND acknowledged_at IS NULL AND {pick}"
                ),
                values,
            ))
            .await
            .map_err(db_err(ctx))?;
        Ok(done.rows_affected())
    }

    /// How many of the view's changes are unread (a draft layer's never are).
    pub async fn unread_count(&self, view: &MemoryView) -> Result<u64, StoreError> {
        if view.layer.is_some() {
            return Ok(0);
        }
        let ctx = "memory::unread_count";
        let row = self
            .db
            .query_one(stmt(
                "SELECT count(*) AS n FROM agent_memory_changes \
                 WHERE agent_slug = $1 AND owner_id IS NOT DISTINCT FROM $2 \
                   AND layer IS NULL AND acknowledged_at IS NULL",
                vec![view.agent.as_str().into(), view.scope.owner_id().into()],
            ))
            .await
            .map_err(db_err(ctx))?;
        let n: i64 = match row {
            Some(r) => r.try_get("", "n").map_err(db_err(ctx))?,
            None => 0,
        };
        Ok(u64::try_from(n).unwrap_or(0))
    }

    /// Per agent with any: its unread live changes and its flagged live files — of the space and
    /// of `personal`'s personal agents (`None`: every user's). The caller still filters by rights.
    pub async fn unread(&self, personal: Option<Uuid>) -> Result<Vec<MemoryUnread>, StoreError> {
        let ctx = "memory::unread";
        let whose = "(owner_id IS NULL OR $1::uuid IS NULL OR owner_id = $1)";
        let mut out: BTreeMap<String, MemoryUnread> = BTreeMap::new();
        for (sql, unread) in [
            (
                format!(
                    "SELECT agent_slug, owner_id, count(*) AS n FROM agent_memory_changes \
                     WHERE acknowledged_at IS NULL AND layer IS NULL AND {whose} \
                     GROUP BY agent_slug, owner_id"
                ),
                true,
            ),
            (
                format!(
                    "SELECT agent_slug, owner_id, count(*) AS n FROM agent_memory_files \
                     WHERE conflict AND layer IS NULL AND {whose} GROUP BY agent_slug, owner_id"
                ),
                false,
            ),
        ] {
            let rows = self
                .db
                .query_all(stmt(&sql, vec![personal.into()]))
                .await
                .map_err(db_err(ctx))?;
            for r in rows {
                let slug: String = r.try_get("", "agent_slug").map_err(db_err(ctx))?;
                let owner: Option<Uuid> = r.try_get("", "owner_id").map_err(db_err(ctx))?;
                let n: i64 = r.try_get("", "n").map_err(db_err(ctx))?;
                let n = u64::try_from(n).unwrap_or(0);
                let entry = match out.entry(slug) {
                    std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::btree_map::Entry::Vacant(e) => {
                        let agent = parse_slug(e.key())?;
                        e.insert(MemoryUnread {
                            scope: Scope::from_owner(owner),
                            agent,
                            unread: 0,
                            conflicts: 0,
                        })
                    }
                };
                if unread {
                    entry.unread = n;
                } else {
                    entry.conflicts = n;
                }
            }
        }
        Ok(out.into_values().collect())
    }

    /// The live files flagged conflict in `scope`, by agent and file.
    pub async fn conflicts(&self, scope: Scope) -> Result<Vec<MemoryConflict>, StoreError> {
        let ctx = "memory::conflicts";
        let rows = self
            .db
            .query_all(stmt(
                "SELECT agent_slug, file, updated_at, content FROM agent_memory_files \
                 WHERE conflict AND layer IS NULL AND owner_id IS NOT DISTINCT FROM $1 \
                 ORDER BY agent_slug, file",
                vec![scope.owner_id().into()],
            ))
            .await
            .map_err(db_err(ctx))?;
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let slug: String = r.try_get("", "agent_slug").map_err(db_err(ctx))?;
            let content: Option<String> = r.try_get("", "content").map_err(db_err(ctx))?;
            out.push(MemoryConflict {
                agent: parse_slug(&slug)?,
                file: r.try_get("", "file").map_err(db_err(ctx))?,
                updated_at: r.try_get("", "updated_at").map_err(db_err(ctx))?,
                markers: content
                    .as_deref()
                    .is_some_and(crate::agent::memory::has_conflict_markers),
            });
        }
        Ok(out)
    }

    /// Deletes the live tombstones deleted before `before` that no unread change names (a
    /// recreation then starts again at version 1, long after any run could hold the old one).
    /// One transaction per agent under its write lock: a write reads its tombstone under that
    /// lock and updates it in place, so the tombstone may not go in between.
    pub async fn purge_tombstones(&self, before: DateTime<Utc>) -> Result<u64, StoreError> {
        let ctx = "memory::purge_tombstones";
        let rows = self
            .db
            .query_all(stmt(
                "SELECT DISTINCT agent_slug FROM agent_memory_files \
                 WHERE layer IS NULL AND deleted_at < $1",
                vec![before.into()],
            ))
            .await
            .map_err(db_err(ctx))?;
        let mut deleted = 0;
        for r in rows {
            let slug: String = r.try_get("", "agent_slug").map_err(db_err(ctx))?;
            let txn = self.db.begin().await.map_err(db_err(ctx))?;
            xact_lock(&txn, LOCK_CLASS, &slug, ctx).await?;
            let done = txn
                .execute(stmt(
                    "DELETE FROM agent_memory_files f \
                     WHERE f.agent_slug = $2 AND f.layer IS NULL AND f.deleted_at < $1 \
                       AND NOT EXISTS (SELECT 1 FROM agent_memory_changes c \
                         WHERE c.agent_slug = f.agent_slug AND c.file = f.file \
                           AND c.layer IS NULL AND c.acknowledged_at IS NULL)",
                    vec![before.into(), slug.into()],
                ))
                .await
                .map_err(db_err(ctx))?;
            txn.commit().await.map_err(db_err(ctx))?;
            deleted += done.rows_affected();
        }
        Ok(deleted)
    }

    /// Deletes the acknowledged changes older than `before`; unread ones stay.
    pub async fn purge_changes(&self, before: DateTime<Utc>) -> Result<u64, StoreError> {
        let done = self
            .db
            .execute(stmt(
                "DELETE FROM agent_memory_changes \
                 WHERE acknowledged_at IS NOT NULL AND at < $1",
                vec![before.into()],
            ))
            .await
            .map_err(db_err("memory::purge_changes"))?;
        Ok(done.rows_affected())
    }
}
