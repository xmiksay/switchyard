//! Versions, drafts and approval of space objects (roadmap 2c, I8).
//!
//! **Live tables hold only the approved state** (R2c/T1): `resolve`, `runtime`, MCP and every
//! personal object read them exactly as before. A change to a space object is a *pending
//! version* (its canonical [`content::Content`]) beside the approved one; at most one per object,
//! edited in place. A change cascades a re-pinned pending version up to every dependent
//! (instance → script → endpoint), so widening an endpoint never happens silently
//! (identity §7). The pending versions connected by references form a *change set*
//! ([`graph`]); an approver approves or rejects a whole set, by the hash the UI showed.
//!
//! One mechanism does the rest: [`materialize`] writes versions into the live tables through
//! the ordinary stores. Approval materializes a set inside one transaction and commits it;
//! validating a draft, previewing a set's tools and planning a draft run materialize into a
//! transaction that is rolled back.

pub mod apply;
pub mod approve;
pub mod content;
pub mod draft;
mod draft_persist;
pub mod graph;
pub mod hash;
mod heads;
pub mod materialize;
pub mod preview;
pub mod problems;
pub mod read;

pub use apply::{ApplyError, propose_and_apply};
pub use approve::{
    ChangeEntry, ChangeKind, ChangeSet, DecideError, approve, change_sets, discard, load_set,
    reject,
};
pub use draft::{DraftChange, DraftError, propose, propose_in};
pub use materialize::{MaterializeError, materialize};
pub use preview::{draft_agent_package, draft_package, draft_plans};
pub use read::{ObjectVersions, object, objects};

use crate::model::VersionRecord;
use crate::store::{Conn, Stores};

/// Materializes `versions` into `stores`' transaction and checks the space that results
/// ([`problems::space_problems`]). Only a problem the change **introduces** refuses it (issue #52):
/// one the current space already has — a read endpoint listing a script m0018 made `write` — keeps
/// failing to plan, but blocks neither an unrelated change nor a fix. A different error on an
/// object that already fails is a new problem ([`problems::Problems`]). The caller commits
/// (an approval) or rolls back (a draft check). Every new problem found, as messages.
pub(crate) async fn check<C: Conn>(
    stores: &Stores<C>,
    versions: &[VersionRecord],
) -> Result<(), Vec<String>> {
    let refs: Vec<&VersionRecord> = versions.iter().collect();
    let fail = |e: &dyn std::fmt::Display| vec![e.to_string()];
    // The common case, a clean space, materializes once; the baseline is read only when the
    // result has problems, from the state before the change (the savepoint rolled back).
    let sp = stores.begin().await.map_err(|e| fail(&e))?;
    let staged = stores.in_txn(&sp);
    materialize(&staged, &refs).await.map_err(|e| fail(&e))?;
    let after = problems::space_problems(&staged).await?;
    if after.is_empty() {
        return sp.commit().await.map_err(|e| fail(&e));
    }
    sp.rollback().await.map_err(|e| fail(&e))?;
    let before = problems::space_problems(stores).await?;
    let new = problems::introduced(&before, &after);
    if !new.is_empty() {
        return Err(new);
    }
    materialize(stores, &refs).await.map_err(|e| fail(&e))
}
