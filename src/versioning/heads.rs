//! The current state of every space object as versions: its approved version (alive or a
//! tombstone) and its pending one. [`Heads::recompute`] is the cascade: it re-pins and re-hashes
//! every pending version and gives every approved object whose dependencies moved a re-pinned
//! pending version, in dependency rank, so the change reaches endpoints (identity §7).

use std::collections::{BTreeMap, BTreeSet};

use chrono::Utc;
use serde_json::Value;
use uuid::Uuid;

use crate::model::{ObjectKey, VersionRecord, VersionStatus};

use super::content::refs_of;
use super::graph::{self, Node};
use super::hash::version_hash;

/// What persisting has to do with an object's pending version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Op {
    Keep,
    Insert,
    Update,
}

#[derive(Debug, Clone)]
pub(crate) struct Head {
    pub approved: Option<VersionRecord>,
    pub pending: Option<VersionRecord>,
    pub op: Op,
    /// A pending version of a never-approved object that was withdrawn.
    pub withdrawn: Option<Uuid>,
    /// The pending version's author as stored when the heads were read, before this proposal
    /// names a new one: `update_pending` empties the draft state layer when they differ (issue
    /// #84) and trusts this value. Only heads read in the proposal's transaction after
    /// `VersionStore::lock` (`draft::propose_in`) may reach `draft_persist`; heads read without
    /// the lock (`read`, `approve::load_set`) are for display and checks only — a takeover
    /// committed after them would go unseen and hand the layer on.
    pub stored_author: Option<Uuid>,
}

impl Head {
    /// An object with no version yet: nothing approved or pending, nothing to do.
    pub fn empty() -> Self {
        Head {
            approved: None,
            pending: None,
            op: Op::Keep,
            withdrawn: None,
            stored_author: None,
        }
    }

    /// The version the object currently is (pending over approved); `None` for a dead object.
    pub fn current(&self) -> Option<&VersionRecord> {
        self.pending
            .as_ref()
            .or(self.approved.as_ref().filter(|a| !a.deleted))
    }

    /// The approved version, if the object is alive in the live tables.
    pub fn live(&self) -> Option<&VersionRecord> {
        self.approved.as_ref().filter(|a| !a.deleted)
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Heads(pub BTreeMap<ObjectKey, Head>);

impl Heads {
    pub fn from_versions(versions: Vec<VersionRecord>) -> Self {
        let mut map: BTreeMap<ObjectKey, Head> = BTreeMap::new();
        for v in versions {
            let head = map.entry(v.key()).or_insert_with(Head::empty);
            match v.status {
                VersionStatus::Pending => {
                    head.stored_author = v.author;
                    head.pending = Some(v);
                }
                VersionStatus::Approved => head.approved = Some(v),
                _ => {}
            }
        }
        Self(map)
    }

    pub fn pending(&self) -> impl Iterator<Item = &VersionRecord> {
        self.0.values().filter_map(|h| h.pending.as_ref())
    }

    /// Every reference an object makes, in its approved and its pending content.
    pub fn refs(&self, key: &ObjectKey) -> BTreeSet<ObjectKey> {
        let Some(head) = self.0.get(key) else {
            return BTreeSet::new();
        };
        let mut out = BTreeSet::new();
        for v in [&head.approved, &head.pending].into_iter().flatten() {
            out.extend(refs_of(v.kind, &v.content));
        }
        out
    }

    /// The change sets of the pending versions.
    pub fn change_sets(&self) -> Vec<BTreeSet<Uuid>> {
        let nodes: Vec<Node> = self
            .pending()
            .map(|v| Node {
                version: v.id,
                key: v.key(),
                refs: self.refs(&v.key()),
            })
            .collect();
        graph::change_sets(&nodes)
    }

    /// The change set holding pending version `id`.
    pub fn set_of(&self, id: Uuid) -> Option<BTreeSet<Uuid>> {
        self.change_sets().into_iter().find(|s| s.contains(&id))
    }

    /// Every object, each after the objects its current version references (kind rank, then
    /// slug, breaks ties). Endpoints nest endpoints and scripts call them (roadmap 2d), so kind
    /// rank alone is no order; `Err` names a reference cycle.
    pub fn dependency_order(&self) -> Result<Vec<ObjectKey>, Vec<ObjectKey>> {
        let nodes: Vec<ObjectKey> = self.0.keys().cloned().collect();
        let edges: BTreeMap<ObjectKey, BTreeSet<ObjectKey>> = self
            .0
            .iter()
            .filter_map(|(k, h)| {
                let v = h.current().filter(|v| !v.deleted)?;
                Some((k.clone(), refs_of(v.kind, &v.content)))
            })
            .collect();
        crate::model::graph::dependency_order(&nodes, &edges)
    }

    /// Re-pins and re-hashes in dependency order; an approved object whose dependencies moved
    /// gets a re-pinned pending version authored by `author` (an existing pending version keeps
    /// its author, roadmap §4 §4/B3). `Err` names a reference cycle, which nothing may approve.
    pub fn recompute(&mut self, author: Option<Uuid>) -> Result<(), Vec<ObjectKey>> {
        for key in self.dependency_order()? {
            self.recompute_one(&key, author);
        }
        Ok(())
    }

    fn recompute_one(&mut self, key: &ObjectKey, author: Option<Uuid>) {
        let Some(current) = self.0.get(key).and_then(Head::current).cloned() else {
            return;
        };
        let deps = if current.deleted {
            BTreeSet::new()
        } else {
            refs_of(current.kind, &current.content)
        };
        let mut pins = BTreeMap::new();
        let mut dep_hashes = BTreeMap::new();
        for d in &deps {
            if let Some(dv) = self.0.get(d).and_then(Head::current) {
                pins.insert(dv.object_id, dv.id);
                dep_hashes.insert(format!("{}:{}", d.0, d.1), dv.hash.clone());
            }
        }
        let hash = version_hash(
            current.kind,
            current.slug.as_str(),
            current.deleted,
            &current.content,
            &dep_hashes,
        );
        let Some(head) = self.0.get_mut(key) else {
            return;
        };
        match &mut head.pending {
            Some(p) => {
                if p.hash != hash || p.pins != pins {
                    p.hash = hash;
                    p.pins = pins;
                    if head.op == Op::Keep {
                        head.op = Op::Update;
                    }
                }
            }
            None => {
                if current.hash != hash {
                    head.pending = Some(new_pending(
                        &current,
                        current.content.clone(),
                        false,
                        author,
                        hash,
                        pins,
                    ));
                    head.op = Op::Insert;
                }
            }
        }
    }
}

/// A fresh pending version of the object `base` belongs to.
pub(crate) fn new_pending(
    base: &VersionRecord,
    content: Value,
    deleted: bool,
    author: Option<Uuid>,
    hash: String,
    pins: BTreeMap<Uuid, Uuid>,
) -> VersionRecord {
    let now = Utc::now();
    VersionRecord {
        id: Uuid::new_v4(),
        object_id: base.object_id,
        kind: base.kind,
        slug: base.slug.clone(),
        status: VersionStatus::Pending,
        deleted,
        content,
        hash,
        author,
        change_set: None,
        pins,
        has_sealed: false,
        plugin: base.plugin,
        created_at: now,
        updated_at: now,
    }
}
