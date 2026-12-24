//! Versions, drafts and approval of space objects (roadmap 2c, I8).
//!
//! **Live tables hold only the approved state** (T1): `resolve`, `runtime`, MCP and every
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

pub mod content;
pub mod graph;
pub mod hash;
