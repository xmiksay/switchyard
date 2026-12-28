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

use crate::model::{Scope, VersionRecord};
use crate::store::{Conn, Stores};

/// Materializes `versions` into `stores`' transaction and checks the space that results: the
/// pack rules over every space definition and a plan for every space endpoint and command. The caller
/// commits (an approval) or rolls back (a draft check). Every problem found, as messages.
pub(crate) async fn check<C: Conn>(
    stores: &Stores<C>,
    versions: &[VersionRecord],
) -> Result<(), Vec<String>> {
    let refs: Vec<&VersionRecord> = versions.iter().collect();
    materialize(stores, &refs)
        .await
        .map_err(|e| vec![e.to_string()])?;
    crate::pack::snapshot::validate_scope(stores, Scope::Space).await?;
    let endpoints = stores
        .endpoint()
        .list_all(Scope::Space)
        .await
        .map_err(|e| vec![e.to_string()])?;
    let mut errors = Vec::new();
    for e in endpoints {
        if let Err(err) = crate::resolve::build_plan(stores, Scope::Space, &e.slug).await {
            errors.push(format!("endpoint {:?}: {err}", e.slug.as_str()));
        }
    }
    // A command no endpoint lists still runs through scripts and test runs (Fáze 4): its
    // setup instances must plan too (`token`/`app` instances only).
    let commands = stores
        .command()
        .list_all(Scope::Space)
        .await
        .map_err(|e| vec![e.to_string()])?;
    for c in commands {
        let item = crate::model::EndpointItem::Command(c.slug.clone());
        if let Err(err) = crate::resolve::build_package_plan(stores, Scope::Space, &item).await {
            errors.push(format!("command {:?}: {err}", c.slug.as_str()));
        }
    }
    // Every space agent plans (Fáze 7): nothing it reaches is delegated or personal, its setup
    // instances stay on their origins.
    let agents = stores
        .agent()
        .list_all(Scope::Space)
        .await
        .map_err(|e| vec![e.to_string()])?;
    for a in agents {
        if let Err(err) = crate::resolve::agent::agent_package(stores, Scope::Space, &a.slug).await
        {
            errors.push(format!("agent {:?}: {err}", a.slug.as_str()));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}
