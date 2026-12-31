//! One memory write (issue #65): one transaction under the agent's advisory lock — the layer's
//! liveness first (`state_layers::draft_alive`, the same lock order as script state), then the
//! lock, then read, decide, check the limits, write the row and log the change.
//!
//! A live write takes the agent's row (`FOR KEY SHARE`) under the lock: an agent deleted
//! meanwhile refuses it `gone`, so no memory row outlives the agent's deletion trigger (m0031).
//!
//! A run's write never fails on a stale version (Rozhodnutí #65/7): a stale put merges — the
//! brief is the last write's, the body keeps both between markers and the file is flagged
//! `conflict`; a stale delete keeps the file (newer content beats a delete) and flags it; a put
//! over a file deleted meanwhile recreates it. A run never conflicts with itself: a stale version
//! the same run last wrote is a fast-forward (the runner's coalesced re-sends, its final sweep),
//! except over a file flagged `conflict`: there only a put at the current version (the runner wrote
//! the merge back, so the agent saw the markers) is clean, and it clears the flag once the markers
//! are gone; a stale one merges again.
//! A person's write never merges: a stale version is [`MemoryWriteOutcome::Stale`] and changes
//! nothing; their save (even of unchanged content: a stale delete's flag has no markers to edit
//! away) or delete clears the flag, and their change is logged read by them.
//! A merge is exempt from `max_bytes`: refusing it would lose the run's write with no conflict
//! recorded; the next write must shrink the memory again. It still never passes the per-file cap
//! (`MAX_MEMORY_BYTES`), or repeated stale puts would nest without bound: a merge past it keeps
//! only the incoming side, flagged `conflict` and logged a `conflict` change whose `before` holds
//! the replaced side.

use sea_orm::{ConnectionTrait, TransactionTrait};

use crate::agent::memory::{self, MemoryLimits, MemoryRefusal};
use crate::command::output::mask_text;
use crate::model::{
    MemoryAuthor, MemoryChangeKind, MemoryEdit, MemoryFile, MemoryView, MemoryWrite,
    MemoryWriteOutcome,
};

use super::advisory::xact_lock;
use super::memory::{MemoryStore, usage_of};
use super::memory_sql::{
    LOCK_CLASS, NewChange, NewRow, effective_all, file_from_row, log_change, upsert, view_values,
};
use super::state_layers::draft_alive;
use super::stmt;
use super::{StoreError, db_err};

/// What a write decided before the limits.
struct Decision {
    kind: MemoryChangeKind,
    /// The new content; `None`: a tombstone.
    content: Option<String>,
    conflict: bool,
    /// A stale put merged: exempt from the byte limits, since the run's write must not be lost.
    merged: bool,
}

fn refused(r: MemoryRefusal) -> Result<MemoryWriteOutcome, StoreError> {
    Ok(MemoryWriteOutcome::Refused(r))
}

impl MemoryStore {
    /// Applies `w` to `view`, masking a put's content against `secrets` first. A refusal changes
    /// nothing; so does a person's stale write.
    pub async fn apply(
        &self,
        view: &MemoryView,
        w: &MemoryWrite,
        limits: MemoryLimits,
        secrets: &[Vec<u8>],
    ) -> Result<MemoryWriteOutcome, StoreError> {
        let ctx = "memory::apply";
        if !memory::valid_file(&w.file) {
            return refused(MemoryRefusal::BadSlug);
        }
        let sent = match &w.edit {
            MemoryEdit::Put(content) => {
                if !limits.enabled() {
                    return refused(MemoryRefusal::Disabled);
                }
                if let Err(r) = memory::parse(content) {
                    return refused(r);
                }
                Some(content.as_str())
            }
            MemoryEdit::Delete => None,
        };
        let masked = sent.map(|c| mask_text(c, secrets));
        let txn = self.db.begin().await.map_err(db_err(ctx))?;
        match draft_alive(&txn, view.layer, ctx).await {
            Err(StoreError::DraftLayerGone) => return refused(MemoryRefusal::LayerGone),
            other => other?,
        }
        xact_lock(&txn, LOCK_CLASS, view.agent.as_str(), ctx).await?;
        if view.layer.is_none() && !agent_held(&txn, view, ctx).await? {
            return refused(MemoryRefusal::Gone);
        }
        let rows = txn
            .query_all(stmt(&effective_all(), view_values(view)))
            .await
            .map_err(db_err(ctx))?;
        let mut files = Vec::with_capacity(rows.len());
        let mut own = None;
        for r in &rows {
            let (id, f) = file_from_row(r, ctx)?;
            if f.file == w.file && f.in_layer == view.layer.is_some() {
                own = Some(id);
            }
            files.push(f);
        }
        let current = files.iter().find(|f| f.file == w.file).cloned();
        let decision = match decide(current.as_ref(), w, masked.as_deref()) {
            Ok(Some(d)) => d,
            Ok(None) => {
                // Nothing to change: the same content, or a delete of nothing.
                return Ok(unchanged(current.as_ref(), sent));
            }
            Err(outcome) => return Ok(outcome),
        };
        if let Some(content) = &decision.content {
            let parsed_ok = memory::parse(content).is_ok();
            let others = usage_of(&files, Some(&w.file));
            let was = current.as_ref().filter(|c| !c.deleted());
            let new_total = others.bytes + content.len() as u64;
            let old_total = others.bytes + was.map_or(0, |c| c.bytes);
            if was.is_none() && others.files + 1 > u64::from(limits.max_files) {
                return refused(MemoryRefusal::TooManyFiles);
            }
            let over_total = new_total > limits.max_bytes && new_total > old_total;
            if (over_total && !decision.merged) || content.len() as u64 > memory::MAX_MEMORY_BYTES {
                return refused(MemoryRefusal::TooLarge);
            }
            if !parsed_ok {
                // Masking emptied the brief: what would be stored is no memory.
                return refused(MemoryRefusal::BadH1);
            }
        }
        let version = current.as_ref().map_or(1, |c| c.version + 1);
        let h1 = decision
            .content
            .as_deref()
            .and_then(|c| memory::parse(c).ok().map(|p| p.h1.to_owned()));
        upsert(
            &txn,
            view,
            &w.file,
            own,
            &NewRow {
                content: decision.content.as_deref(),
                h1: h1.as_deref(),
                version,
                conflict: decision.conflict,
                by: w.by,
            },
            ctx,
        )
        .await?;
        let before = current
            .as_ref()
            .and_then(|c| Some((c.h1.as_deref()?, c.content.as_deref()?)));
        let after = match (h1.as_deref(), decision.content.as_deref()) {
            (Some(h), Some(c)) => Some((h, c)),
            _ => None,
        };
        log_change(
            &txn,
            view,
            &NewChange {
                file: &w.file,
                kind: decision.kind,
                version,
                base: w.base,
                by: w.by,
                before,
                after,
            },
            ctx,
        )
        .await?;
        txn.commit().await.map_err(db_err(ctx))?;
        Ok(match decision.content {
            None => MemoryWriteOutcome::Deleted { version },
            Some(stored) => MemoryWriteOutcome::Stored {
                version,
                conflict: decision.conflict,
                content: (Some(stored.as_str()) != sent).then_some(stored),
            },
        })
    }
}

/// Whether the live agent still exists, key-share-locked until the write commits: its deletion
/// (whose trigger forgets the live memory) waits for the write and then removes it too, and a
/// write after the deletion finds no agent — no memory row outlives its agent.
async fn agent_held(
    txn: &impl ConnectionTrait,
    view: &MemoryView,
    ctx: &'static str,
) -> Result<bool, StoreError> {
    let row = txn
        .query_one(stmt(
            "SELECT 1 AS one FROM agents WHERE slug = $1 AND owner_id IS NOT DISTINCT FROM $2 \
             FOR KEY SHARE",
            vec![view.agent.as_str().into(), view.scope.owner_id().into()],
        ))
        .await
        .map_err(db_err(ctx))?;
    Ok(row.is_some())
}

/// The answer to a write that changed nothing.
fn unchanged(current: Option<&MemoryFile>, sent: Option<&str>) -> MemoryWriteOutcome {
    match current {
        Some(c) if !c.deleted() => MemoryWriteOutcome::Stored {
            version: c.version,
            conflict: c.conflict,
            content: (c.content.as_deref() != sent)
                .then(|| c.content.clone())
                .flatten(),
        },
        Some(c) => MemoryWriteOutcome::Deleted { version: c.version },
        None => MemoryWriteOutcome::Deleted { version: 0 },
    }
}

/// What `w` does to `current` (the file as the view sees it). `Ok(None)`: nothing to do;
/// `Err`: a person's write refused without a change.
fn decide(
    current: Option<&MemoryFile>,
    w: &MemoryWrite,
    masked: Option<&str>,
) -> Result<Option<Decision>, MemoryWriteOutcome> {
    let live = current.filter(|c| !c.deleted());
    // A run's own stale version is a fast-forward — except over a conflict: the runner may not
    // have written the merge back (the agent edited the file again first), so its next put can
    // lack the other side's body. Only a put at the current version may resolve a conflict.
    let flagged = live.is_some_and(|c| c.conflict);
    let same_run = !flagged
        && matches!(w.by, MemoryAuthor::Run(r) if current.and_then(|c| c.updated_by_run) == Some(r));
    let person = matches!(w.by, MemoryAuthor::User(_));
    let at_current = match current {
        None => w.base.is_none(),
        Some(c) if c.deleted() => w.base.is_none() || w.base == Some(c.version),
        Some(c) => w.base == Some(c.version),
    };
    let clean = at_current || same_run;
    if person && masked.is_none() && live.is_none() {
        return Err(MemoryWriteOutcome::Missing);
    }
    if person && !clean {
        return Err(MemoryWriteOutcome::Stale {
            current: live.map(|c| c.version),
        });
    }
    match (masked, live) {
        // A put over no file (or a tombstone): created — over a delete made meanwhile, newer
        // content beats the delete, logged as a conflict.
        (Some(new), None) => Ok(Some(Decision {
            kind: if clean {
                MemoryChangeKind::Create
            } else {
                MemoryChangeKind::Conflict
            },
            content: Some(new.to_owned()),
            conflict: false,
            merged: false,
        })),
        (Some(new), Some(c)) => {
            let stored = c.content.as_deref().unwrap_or_default();
            // A person's save of a flagged file resolves it, even unchanged: a stale delete
            // flags the file with no markers to edit away.
            if stored == new && !(person && c.conflict) {
                return Ok(None);
            }
            if clean {
                return Ok(Some(Decision {
                    kind: MemoryChangeKind::Update,
                    content: Some(new.to_owned()),
                    // A person's save resolves; a run's clean write keeps the flag only while
                    // the markers stay.
                    conflict: !person && c.conflict && memory::has_conflict_markers(new),
                    merged: false,
                }));
            }
            let run = match w.by {
                MemoryAuthor::Run(r) => r,
                MemoryAuthor::User(u) => u,
            };
            let merged = memory::merge(stored, new, run);
            if merged.len() as u64 > memory::MAX_MEMORY_BYTES {
                // Both sides do not fit one file: the incoming one is kept, flagged; the stored
                // one stays in the change log's `before`.
                return Ok(Some(Decision {
                    kind: MemoryChangeKind::Conflict,
                    content: Some(new.to_owned()),
                    conflict: true,
                    merged: true,
                }));
            }
            let markers = merged != new;
            Ok(Some(Decision {
                kind: if markers {
                    MemoryChangeKind::Conflict
                } else {
                    MemoryChangeKind::Update
                },
                conflict: markers || (c.conflict && memory::has_conflict_markers(&merged)),
                content: Some(merged),
                merged: true,
            }))
        }
        (None, None) => Ok(None),
        (None, Some(_)) if clean => Ok(Some(Decision {
            kind: MemoryChangeKind::Delete,
            content: None,
            conflict: false,
            merged: false,
        })),
        // A run's delete from a stale version: the newer content stays, flagged.
        (None, Some(c)) => Ok(Some(Decision {
            kind: MemoryChangeKind::Conflict,
            content: c.content.clone(),
            conflict: true,
            merged: false,
        })),
    }
}
