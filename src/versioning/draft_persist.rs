//! Writing a proposal's heads ([`persist`]) and picking the change sets it affects, split out of
//! `draft.rs` to keep both files under the line cap.

use std::collections::BTreeSet;

use uuid::Uuid;

use crate::model::{ObjectKey, VersionRecord};
use crate::store::{Conn, Stores};

use super::draft::DraftError;
use super::heads::{Heads, Op};

/// "references form a cycle: endpoint:a → script:s → endpoint:a".
pub(crate) fn cycle_message(cycle: &[ObjectKey]) -> String {
    let path: Vec<String> = cycle
        .iter()
        .map(|(k, s)| format!("{k}:{}", s.as_str()))
        .collect();
    format!("references form a cycle: {}", path.join(" → "))
}

pub(super) async fn persist<C: Conn>(tx: &Stores<C>, heads: &Heads) -> Result<(), DraftError> {
    let versions = tx.version();
    // Dependency order: a pin only ever names a version written before it.
    let order = heads
        .dependency_order()
        .map_err(|cycle| DraftError::Invalid(vec![cycle_message(&cycle)]))?;
    for head in order.iter().filter_map(|k| heads.0.get(k)) {
        match (&head.pending, head.op) {
            (Some(p), Op::Insert) => versions.insert(p).await?,
            (Some(p), Op::Update) => versions.update_pending(p, head.stored_author).await?,
            _ => {}
        }
    }
    // Withdrawals last: the pins naming them were just recomputed away — except the pins of
    // other withdrawn drafts (a plugin's whole install withdrawn at once), so drop those first.
    let withdrawn: Vec<Uuid> = heads.0.values().filter_map(|h| h.withdrawn).collect();
    for id in &withdrawn {
        versions.clear_pins(*id).await?;
    }
    for id in withdrawn {
        versions.delete_pending(id).await?;
    }
    Ok(())
}

/// The pending versions of every change set that holds a touched object or an object referencing
/// one (a withdrawn draft leaves only its referrers to check).
pub(super) fn affected_versions(
    heads: &Heads,
    touched: &BTreeSet<ObjectKey>,
) -> Vec<VersionRecord> {
    let seeds: BTreeSet<Uuid> = heads
        .pending()
        .filter(|v| touched.contains(&v.key()) || !heads.refs(&v.key()).is_disjoint(touched))
        .map(|v| v.id)
        .collect();
    let ids: BTreeSet<Uuid> = heads
        .change_sets()
        .into_iter()
        .filter(|s| !s.is_disjoint(&seeds))
        .flatten()
        .collect();
    heads
        .pending()
        .filter(|v| ids.contains(&v.id))
        .cloned()
        .collect()
}
