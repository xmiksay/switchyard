//! "Save and approve" (roadmap Fáze H): without four eyes, an approver proposes a change and
//! approves its change set in **one transaction** — the ordinary [`propose_in`] and the ordinary
//! decision ([`decide_in`]: validate, materialize, re-check triggers, bump the generation). The
//! audit stays whole: a normal version with its pins and hash, a `change_sets` row decided by its
//! author with `applied_directly`. A set holding anybody else's pending version is refused —
//! that one still goes through Changes. Any failure rolls back the draft too.

use std::collections::BTreeSet;

use sea_orm::TransactionTrait;

use crate::authz::Approver;
use crate::model::{Decision, VersionRecord};
use crate::store::{Audit, Stores};

use super::approve::{DecideError, authors_in, db, decide_in};
use super::draft::{DraftChange, DraftError, propose_in};

#[derive(Debug, thiserror::Error)]
pub enum ApplyError {
    #[error(transparent)]
    Draft(#[from] DraftError),
    /// The change set holds a pending version someone else wrote.
    #[error("the change set holds other people's changes; approve it in Changes")]
    OtherAuthors,
    #[error(transparent)]
    Decide(#[from] DecideError),
}

/// Proposes `changes` as `who` and approves every change set they land in, all or nothing.
/// Returns the versions as proposed (a withdrawn never-approved draft has none to approve).
pub async fn propose_and_apply(
    stores: &Stores,
    who: &Approver,
    changes: Vec<DraftChange>,
) -> Result<Vec<VersionRecord>, ApplyError> {
    let by = who.user_id();
    let txn = stores.db().begin().await.map_err(db)?;
    let proposed = propose_in(stores, &txn, Some(by), changes).await?;
    for version in &proposed {
        let authors = match authors_in(stores, &txn, version.id).await {
            Ok(a) => a,
            // An earlier set of this same change already closed it.
            Err(DecideError::NotFound) => continue,
            Err(e) => return Err(e.into()),
        };
        if authors != BTreeSet::from([Some(by)]) {
            return Err(ApplyError::OtherAuthors);
        }
        decide_in(
            stores,
            &txn,
            version.id,
            None,
            Decision::Approved,
            by,
            Audit {
                four_eyes: false,
                applied_directly: true,
            },
        )
        .await?;
    }
    txn.commit().await.map_err(db)?;
    Ok(proposed)
}
