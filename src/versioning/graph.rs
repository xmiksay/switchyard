//! Change sets (R2c/T4): the connected components of the pending versions, two pending versions
//! being connected when either object references the other — in its approved or its pending
//! content, so a removed reference (an endpoint that stopped listing an instance being deleted)
//! still ties the two together. Computed on read and on approval, never stored.

use std::collections::{BTreeMap, BTreeSet};

use uuid::Uuid;

use crate::model::ObjectKey;

/// One pending version as the graph sees it.
#[derive(Debug, Clone)]
pub struct Node {
    pub version: Uuid,
    pub key: ObjectKey,
    /// What the object references in its approved and its pending content.
    pub refs: BTreeSet<ObjectKey>,
}

/// The change sets, each a set of pending version ids, ordered by their smallest id.
pub fn change_sets(nodes: &[Node]) -> Vec<BTreeSet<Uuid>> {
    let index: BTreeMap<&ObjectKey, usize> =
        nodes.iter().enumerate().map(|(i, n)| (&n.key, i)).collect();
    let mut parent: Vec<usize> = (0..nodes.len()).collect();
    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for (i, node) in nodes.iter().enumerate() {
        for r in &node.refs {
            if let Some(&j) = index.get(r) {
                let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                parent[a] = b;
            }
        }
    }
    let mut sets: BTreeMap<usize, BTreeSet<Uuid>> = BTreeMap::new();
    for (i, node) in nodes.iter().enumerate() {
        let root = find(&mut parent, i);
        sets.entry(root).or_default().insert(node.version);
    }
    let mut out: Vec<_> = sets.into_values().collect();
    out.sort_by_key(|s| s.first().copied());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ObjectKind;

    fn key(kind: ObjectKind, s: &str) -> ObjectKey {
        (kind, s.parse().unwrap())
    }

    fn node(id: u128, k: ObjectKey, refs: &[ObjectKey]) -> Node {
        Node {
            version: Uuid::from_u128(id),
            key: k,
            refs: refs.iter().cloned().collect(),
        }
    }

    #[test]
    fn unrelated_versions_are_separate_sets() {
        let sets = change_sets(&[
            node(1, key(ObjectKind::Service, "a"), &[]),
            node(2, key(ObjectKind::Service, "b"), &[]),
        ]);
        assert_eq!(sets.len(), 2);
    }

    #[test]
    fn references_join_transitively() {
        let svc = key(ObjectKind::Service, "crm");
        let inst = key(ObjectKind::Instance, "crm-i");
        let ep = key(ObjectKind::Endpoint, "ep");
        let sets = change_sets(&[
            node(1, svc.clone(), &[]),
            node(2, inst.clone(), std::slice::from_ref(&svc)),
            node(3, ep, std::slice::from_ref(&inst)),
            node(4, key(ObjectKind::Script, "other"), &[]),
        ]);
        assert_eq!(sets.len(), 2);
        assert_eq!(sets[0].len(), 3);
    }

    /// An endpoint that dropped an instance (its approved content still lists it) is in the
    /// same set as the instance's tombstone.
    #[test]
    fn a_removed_reference_still_joins_a_tombstone() {
        let inst = key(ObjectKind::Instance, "gone");
        let sets = change_sets(&[
            node(1, inst.clone(), &[]),
            node(2, key(ObjectKind::Endpoint, "ep"), &[inst]),
        ]);
        assert_eq!(sets.len(), 1);
    }

    #[test]
    fn a_reference_to_an_approved_object_joins_nothing() {
        let sets = change_sets(&[node(
            1,
            key(ObjectKind::Endpoint, "ep"),
            &[key(ObjectKind::Instance, "approved-only")],
        )]);
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].len(), 1);
    }
}
