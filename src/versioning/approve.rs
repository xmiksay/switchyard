//! Change sets as the approver sees them, and deciding one: approve, reject or discard the
//! whole set, by the hash the UI showed (approvals.md). Approval switches every version of the
//! set in **one transaction** — materialize, validate, close, bump the generation once — so the
//! space never runs a new service with an old package.

use std::collections::BTreeSet;

use sea_orm::{DatabaseTransaction, TransactionTrait};
use serde::Serialize;
use uuid::Uuid;

use crate::authz::Approver;
use crate::model::{Decision, VersionRecord};
use crate::store::{Audit, MetaStore, StoreError, Stores};

use super::content::same_content;
use super::hash::set_hash;
use super::heads::Heads;

/// How a pending version changes its object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Created,
    Modified,
    Deleted,
    /// Only its dependencies moved (the cascade, R2c/T14).
    Repinned,
}

#[derive(Debug, Clone)]
pub struct ChangeEntry {
    pub pending: VersionRecord,
    /// The approved version it replaces (`None` for a new object).
    pub approved: Option<VersionRecord>,
    pub change: ChangeKind,
}

#[derive(Debug, Clone)]
pub struct ChangeSet {
    pub hash: String,
    /// In dependency rank.
    pub entries: Vec<ChangeEntry>,
}

impl ChangeSet {
    pub fn authors(&self) -> BTreeSet<Option<Uuid>> {
        self.entries.iter().map(|e| e.pending.author).collect()
    }
}

fn build(heads: &Heads, ids: &BTreeSet<Uuid>) -> ChangeSet {
    let mut entries = Vec::new();
    for head in heads.0.values() {
        let Some(p) = head.pending.as_ref().filter(|p| ids.contains(&p.id)) else {
            continue;
        };
        let approved = head.live().cloned();
        let change = match &approved {
            None => ChangeKind::Created,
            Some(_) if p.deleted => ChangeKind::Deleted,
            Some(a) if same_content(a.kind, &a.content, &p.content) => ChangeKind::Repinned,
            Some(_) => ChangeKind::Modified,
        };
        entries.push(ChangeEntry {
            pending: p.clone(),
            approved,
            change,
        });
    }
    let hashes: Vec<(Uuid, String)> = entries
        .iter()
        .map(|e| (e.pending.id, e.pending.hash.clone()))
        .collect();
    ChangeSet {
        hash: set_hash(&hashes),
        entries,
    }
}

/// Every open change set.
pub async fn change_sets(stores: &Stores) -> Result<Vec<ChangeSet>, StoreError> {
    let heads = Heads::from_versions(stores.version().current().await?);
    Ok(heads
        .change_sets()
        .iter()
        .map(|ids| build(&heads, ids))
        .collect())
}

/// The open change set holding pending version `any_version`.
pub async fn load_set(stores: &Stores, any_version: Uuid) -> Result<Option<ChangeSet>, StoreError> {
    let heads = Heads::from_versions(stores.version().current().await?);
    Ok(heads.set_of(any_version).map(|ids| build(&heads, &ids)))
}

#[derive(Debug, thiserror::Error)]
pub enum DecideError {
    #[error("no open change set holds that version")]
    NotFound,
    /// The set changed since the UI showed it.
    #[error("the change set changed since it was shown; review it again")]
    Stale,
    #[error("four-eyes approval: an author of the change set cannot approve it")]
    FourEyes,
    /// The space after the switch would not validate; nothing was written.
    #[error("the change set does not validate: {}", .0.join("; "))]
    Invalid(Vec<String>),
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// Approves the change set holding `any_version`, if its hash still equals `shown_hash` (the
/// hash the UI showed). With `four_eyes`, no author of the set may approve it. Returns the
/// `change_sets` row id.
pub async fn approve(
    stores: &Stores,
    who: &Approver,
    any_version: Uuid,
    shown_hash: &str,
    four_eyes: bool,
) -> Result<Uuid, DecideError> {
    decide(
        stores,
        any_version,
        shown_hash,
        Decision::Approved,
        who.user_id(),
        four_eyes,
    )
    .await
}

/// Rejects the whole change set: its pending versions become `rejected`, production is
/// untouched.
pub async fn reject(
    stores: &Stores,
    who: &Approver,
    any_version: Uuid,
    shown_hash: &str,
) -> Result<Uuid, DecideError> {
    decide(
        stores,
        any_version,
        shown_hash,
        Decision::Rejected,
        who.user_id(),
        false,
    )
    .await
}

/// Discards the whole change set — the drafts are shared, so an editor withdraws them as a set
/// (R2c/T11); `editor` comes from `authz::can_discard`.
pub async fn discard(
    stores: &Stores,
    editor: Uuid,
    any_version: Uuid,
    shown_hash: &str,
) -> Result<Uuid, DecideError> {
    decide(
        stores,
        any_version,
        shown_hash,
        Decision::Discarded,
        editor,
        false,
    )
    .await
}

async fn decide(
    stores: &Stores,
    any_version: Uuid,
    shown_hash: &str,
    decision: Decision,
    by: Uuid,
    four_eyes: bool,
) -> Result<Uuid, DecideError> {
    let txn = stores.db().begin().await.map_err(db)?;
    let id = decide_in(
        stores,
        &txn,
        any_version,
        Some(shown_hash),
        decision,
        by,
        Audit {
            four_eyes,
            applied_directly: false,
        },
    )
    .await?;
    txn.commit().await.map_err(db)?;
    Ok(id)
}

pub(super) fn db(e: sea_orm::DbErr) -> DecideError {
    DecideError::Store(crate::store::db_err("versioning::decide")(e))
}

/// [`decide`] inside the caller's transaction, which it neither begins nor commits. `shown_hash`
/// `None` skips the stale check: the caller built the set in this same transaction
/// (`apply::propose_and_apply`). `audit.four_eyes` asks for four eyes on an approval.
pub(super) async fn decide_in(
    stores: &Stores,
    txn: &DatabaseTransaction,
    any_version: Uuid,
    shown_hash: Option<&str>,
    decision: Decision,
    by: Uuid,
    audit: Audit,
) -> Result<Uuid, DecideError> {
    let tx = stores.in_txn(txn);
    tx.version().lock().await?;
    let heads = Heads::from_versions(tx.version().current().await?);
    let ids = heads.set_of(any_version).ok_or(DecideError::NotFound)?;
    let set = build(&heads, &ids);
    if shown_hash.is_some_and(|h| h != set.hash) {
        return Err(DecideError::Stale);
    }
    let enforce_four_eyes = audit.four_eyes && decision == Decision::Approved;
    if enforce_four_eyes && set.authors().contains(&Some(by)) {
        return Err(DecideError::FourEyes);
    }
    let pending: Vec<Uuid> = set.entries.iter().map(|e| e.pending.id).collect();
    let mut previous = Vec::new();
    if decision == Decision::Approved {
        let versions: Vec<VersionRecord> = set.entries.iter().map(|e| e.pending.clone()).collect();
        super::check(&tx, &versions)
            .await
            .map_err(DecideError::Invalid)?;
        // Rozhodnutí 3/O2: a trigger the new space breaks does not block the approval; it is
        // marked (its `problems`) and refused on every fire until a check clears it.
        let broken = crate::trigger::recheck_all(&tx).await?;
        if broken > 0 {
            tracing::warn!(broken, "approval: triggers whose target no longer checks");
        }
        for e in &set.entries {
            if let Some(a) = heads
                .0
                .get(&e.pending.key())
                .and_then(|h| h.approved.as_ref())
            {
                previous.push(a.id);
            }
        }
    }
    let id = tx
        .version()
        .close(
            &pending,
            &previous,
            decision,
            Some(by),
            &set.hash,
            Audit {
                four_eyes: enforce_four_eyes,
                ..audit
            },
        )
        .await?;
    // A rejected or discarded draft-only object leaves no live row: its tags go too (#53).
    if decision != Decision::Approved {
        let keys: Vec<_> = set.entries.iter().map(|e| e.pending.key()).collect();
        tx.tag().forget_unbacked(&keys).await?;
    }
    if decision == Decision::Approved {
        MetaStore::bump_generation_in(txn).await?;
        // An uninstalled plugin's row goes with the last live row pointing at it (Fáze 5).
        tx.plugin().sweep().await?;
    }
    Ok(id)
}

/// The authors of the open change set holding `any_version`, as `txn` sees it.
pub(super) async fn authors_in(
    stores: &Stores,
    txn: &DatabaseTransaction,
    any_version: Uuid,
) -> Result<BTreeSet<Option<Uuid>>, DecideError> {
    let heads = Heads::from_versions(stores.in_txn(txn).version().current().await?);
    let ids = heads.set_of(any_version).ok_or(DecideError::NotFound)?;
    Ok(build(&heads, &ids).authors())
}
