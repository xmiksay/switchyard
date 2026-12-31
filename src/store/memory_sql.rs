//! SQL helpers of [`super::memory::MemoryStore`] (issue #65) — split out to keep its files under
//! the line cap: the row shapes, the overlay of a draft layer over the live files, and the
//! inserts every write ends with.

use sea_orm::{ConnectionTrait, QueryResult};
use uuid::Uuid;

use crate::model::{MemoryAuthor, MemoryChangeKind, MemoryFile, MemoryView};

use super::stmt;
use super::{StoreError, db_err};

/// First key of the two-key advisory lock every memory write of one agent takes (`"SYMM"`).
pub(super) const LOCK_CLASS: i32 = 0x5359_4D4D;

/// The columns of a file row, `id` and `in_layer` included.
pub(super) const FILE_COLS: &str = "id, file, h1, content, version, bytes, conflict, updated_at, \
     updated_by_run, updated_by_user, (layer IS NOT NULL) AS in_layer";

/// Every file a view sees, one row per file: its layer's own row (a tombstone hides the file),
/// else the live one. `$1` agent, `$2` owner, `$3` layer (NULL: the live files only).
pub(super) fn effective_all() -> String {
    format!(
        "SELECT DISTINCT ON (file) {FILE_COLS} FROM agent_memory_files \
         WHERE agent_slug = $1 AND owner_id IS NOT DISTINCT FROM $2 \
           AND (layer = $3 OR layer IS NULL) \
         ORDER BY file, layer NULLS LAST"
    )
}

/// [`effective_all`] of one file, `$4`.
pub(super) fn effective_one() -> String {
    format!(
        "SELECT {FILE_COLS} FROM agent_memory_files \
         WHERE agent_slug = $1 AND owner_id IS NOT DISTINCT FROM $2 \
           AND (layer = $3 OR layer IS NULL) AND file = $4 \
         ORDER BY layer NULLS LAST LIMIT 1"
    )
}

/// How many files and bytes a view holds besides file `$4` (tombstones count nothing) — the
/// limits' input, without reading any text.
pub(super) const USAGE_EXCEPT: &str = "SELECT count(*) AS files, coalesce(sum(bytes), 0)::bigint AS bytes \
     FROM (SELECT DISTINCT ON (file) file, bytes, deleted_at FROM agent_memory_files \
           WHERE agent_slug = $1 AND owner_id IS NOT DISTINCT FROM $2 \
             AND (layer = $3 OR layer IS NULL) \
           ORDER BY file, layer NULLS LAST) e \
     WHERE e.deleted_at IS NULL AND e.file <> $4";

/// `$1`–`$3` of a view.
pub(super) fn view_values(v: &MemoryView) -> Vec<sea_orm::Value> {
    vec![
        v.agent.as_str().into(),
        v.scope.owner_id().into(),
        v.layer_id().into(),
    ]
}

/// A file row with its id.
pub(super) fn file_from_row(
    r: &QueryResult,
    ctx: &'static str,
) -> Result<(Uuid, MemoryFile), StoreError> {
    let bytes: i32 = r.try_get("", "bytes").map_err(db_err(ctx))?;
    Ok((
        r.try_get("", "id").map_err(db_err(ctx))?,
        MemoryFile {
            file: r.try_get("", "file").map_err(db_err(ctx))?,
            h1: r.try_get("", "h1").map_err(db_err(ctx))?,
            content: r.try_get("", "content").map_err(db_err(ctx))?,
            version: r.try_get("", "version").map_err(db_err(ctx))?,
            bytes: u64::try_from(bytes).unwrap_or(0),
            conflict: r.try_get("", "conflict").map_err(db_err(ctx))?,
            updated_at: r.try_get("", "updated_at").map_err(db_err(ctx))?,
            updated_by_run: r.try_get("", "updated_by_run").map_err(db_err(ctx))?,
            updated_by_user: r.try_get("", "updated_by_user").map_err(db_err(ctx))?,
            in_layer: r.try_get("", "in_layer").map_err(db_err(ctx))?,
        },
    ))
}

/// What a write stores in the row: `None` content for a tombstone.
pub(super) struct NewRow<'a> {
    pub content: Option<&'a str>,
    pub h1: Option<&'a str>,
    pub version: i64,
    pub conflict: bool,
    pub by: MemoryAuthor,
}

fn who(by: MemoryAuthor) -> (Option<Uuid>, Option<Uuid>) {
    match by {
        MemoryAuthor::Run(r) => (Some(r), None),
        MemoryAuthor::User(u) => (None, Some(u)),
    }
}

/// Updates row `id`, or inserts the view's own row (a first write of the file, or a layer's
/// first write over a live file).
pub(super) async fn upsert(
    txn: &impl ConnectionTrait,
    view: &MemoryView,
    file: &str,
    own: Option<Uuid>,
    row: &NewRow<'_>,
    ctx: &'static str,
) -> Result<(), StoreError> {
    let (run, user) = who(row.by);
    let bytes = i32::try_from(row.content.map_or(0, str::len)).unwrap_or(i32::MAX);
    let deleted = row.content.is_none();
    let q = match own {
        Some(id) => stmt(
            "UPDATE agent_memory_files SET content = $2, h1 = $3, bytes = $4, version = $5, \
                 conflict = $6, updated_at = now(), updated_by_run = $7, updated_by_user = $8, \
                 deleted_at = CASE WHEN $9 THEN now() END \
             WHERE id = $1",
            vec![
                id.into(),
                row.content.into(),
                row.h1.into(),
                bytes.into(),
                row.version.into(),
                row.conflict.into(),
                run.into(),
                user.into(),
                deleted.into(),
            ],
        ),
        None => stmt(
            "INSERT INTO agent_memory_files (scope_kind, owner_id, agent_slug, layer, file, \
                 content, h1, bytes, version, conflict, updated_by_run, updated_by_user, \
                 deleted_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, \
                 CASE WHEN $13 THEN now() END)",
            vec![
                view.scope.kind().as_db().into(),
                view.scope.owner_id().into(),
                view.agent.as_str().into(),
                view.layer_id().into(),
                file.into(),
                row.content.into(),
                row.h1.into(),
                bytes.into(),
                row.version.into(),
                row.conflict.into(),
                run.into(),
                user.into(),
                deleted.into(),
            ],
        ),
    };
    let done = txn.execute(q).await.map_err(db_err(ctx))?;
    // The row was read under the agent's lock; one gone meanwhile (a retention sweep not taking
    // the lock) must fail the write, never ack a change that stored nothing — the runner retries
    // an `internal` refusal.
    if done.rows_affected() != 1 {
        return Err(StoreError::Internal(
            "the memory file changed under the write".into(),
        ));
    }
    Ok(())
}

/// One logged change.
pub(super) struct NewChange<'a> {
    pub file: &'a str,
    pub kind: MemoryChangeKind,
    pub version: i64,
    pub base: Option<i64>,
    pub by: MemoryAuthor,
    pub before: Option<(&'a str, &'a str)>,
    pub after: Option<(&'a str, &'a str)>,
    /// `before` is the live file a draft layer read through to.
    pub before_live: bool,
}

/// Logs a change. A person's own change is stored read by them — they reviewed it by writing it.
///
/// A run rewriting one file in a loop would grow the unread log without bound, so a run's
/// `update` folds into the file's latest change when that is the same run's unacknowledged
/// `create` or `update`: one row keeps the first `before` (and `base_version`), the latest
/// `after`, version and time. A conflict, a delete or anyone else's change between them starts
/// a new row. Runs under the agent's lock, so "latest" is stable.
pub(super) async fn log_change(
    txn: &impl ConnectionTrait,
    view: &MemoryView,
    c: &NewChange<'_>,
    ctx: &'static str,
) -> Result<(), StoreError> {
    let (run, user) = who(c.by);
    if let (Some(run), MemoryChangeKind::Update) = (run, c.kind)
        && fold_into_latest(txn, view, c, run, ctx).await?
    {
        return Ok(());
    }
    txn.execute(stmt(
        "INSERT INTO agent_memory_changes (scope_kind, owner_id, agent_slug, layer, file, kind, \
             version, base_version, run_id, user_id, h1_before, before, h1_after, after, \
             before_live, acknowledged_by, acknowledged_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $10, \
             CASE WHEN $10 IS NULL THEN NULL ELSE now() END)",
        vec![
            view.scope.kind().as_db().into(),
            view.scope.owner_id().into(),
            view.agent.as_str().into(),
            view.layer_id().into(),
            c.file.into(),
            c.kind.as_str().into(),
            c.version.into(),
            c.base.into(),
            run.into(),
            user.into(),
            c.before.map(|b| b.0).into(),
            c.before.map(|b| b.1).into(),
            c.after.map(|a| a.0).into(),
            c.after.map(|a| a.1).into(),
            c.before_live.into(),
        ],
    ))
    .await
    .map_err(db_err(ctx))?;
    Ok(())
}

/// Folds `c` into the file's latest change if that is `run`'s unacknowledged create or update
/// ([`log_change`]); whether it did.
///
/// The folded change moves to a fresh id (the old row is deleted in the same statement): an
/// acknowledgement by id or `through_id` that a reader sent for the text they saw must never
/// cover the newer text folded in after it.
async fn fold_into_latest(
    txn: &impl ConnectionTrait,
    view: &MemoryView,
    c: &NewChange<'_>,
    run: Uuid,
    ctx: &'static str,
) -> Result<bool, StoreError> {
    let mut values = view_values(view);
    values.extend([
        c.file.into(),
        run.into(),
        c.version.into(),
        c.after.map(|a| a.0).into(),
        c.after.map(|a| a.1).into(),
    ]);
    let done = txn
        .execute(stmt(
            "WITH old AS ( \
                 DELETE FROM agent_memory_changes \
                 WHERE id = (SELECT id FROM agent_memory_changes \
                             WHERE agent_slug = $1 AND owner_id IS NOT DISTINCT FROM $2 \
                               AND layer IS NOT DISTINCT FROM $3 AND file = $4 \
                             ORDER BY id DESC LIMIT 1) \
                   AND run_id = $5 AND acknowledged_at IS NULL AND kind IN ('create', 'update') \
                 RETURNING *) \
             INSERT INTO agent_memory_changes (scope_kind, owner_id, agent_slug, layer, file, kind, \
                 version, base_version, run_id, user_id, h1_before, before, h1_after, after, \
                 before_live) \
             SELECT scope_kind, owner_id, agent_slug, layer, file, kind, $6, base_version, run_id, \
                 user_id, h1_before, before, $7, $8, before_live FROM old",
            values,
        ))
        .await
        .map_err(db_err(ctx))?;
    Ok(done.rows_affected() == 1)
}
