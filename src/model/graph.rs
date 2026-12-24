//! Dependency order over references (roadmap 2d): endpoints nest endpoints and scripts call them,
//! so "kind rank" is no longer an order. Pure; used by pack validation, the version cascade and
//! materialization.

use std::collections::{BTreeMap, BTreeSet};

/// Orders `nodes` so every node comes after the nodes it references (`edges[n]`; references to
/// nodes outside `nodes` are ignored). Ties keep `nodes`' own order, so the result is
/// deterministic. `Err` carries one cycle, as a path that starts and ends with the same node.
pub fn dependency_order<K: Ord + Clone>(
    nodes: &[K],
    edges: &BTreeMap<K, BTreeSet<K>>,
) -> Result<Vec<K>, Vec<K>> {
    let known: BTreeSet<&K> = nodes.iter().collect();
    let mut state: BTreeMap<&K, bool> = BTreeMap::new(); // false: on the path, true: done
    let mut out = Vec::with_capacity(nodes.len());
    for start in nodes {
        let mut path: Vec<&K> = Vec::new();
        visit(start, edges, &known, &mut state, &mut path, &mut out)?;
    }
    Ok(out)
}

fn visit<'a, K: Ord + Clone>(
    node: &'a K,
    edges: &'a BTreeMap<K, BTreeSet<K>>,
    known: &BTreeSet<&'a K>,
    state: &mut BTreeMap<&'a K, bool>,
    path: &mut Vec<&'a K>,
    out: &mut Vec<K>,
) -> Result<(), Vec<K>> {
    match state.get(node) {
        Some(true) => return Ok(()),
        Some(false) => {
            let from = path.iter().position(|n| *n == node).unwrap_or(0);
            let mut cycle: Vec<K> = path[from..].iter().map(|n| (*n).clone()).collect();
            cycle.push(node.clone());
            return Err(cycle);
        }
        None => {}
    }
    state.insert(node, false);
    path.push(node);
    if let Some(deps) = edges.get(node) {
        for dep in deps.iter().filter(|d| known.contains(d)) {
            visit(dep, edges, known, state, path, out)?;
        }
    }
    path.pop();
    state.insert(node, true);
    out.push(node.clone());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edges(
        list: &[(&'static str, &[&'static str])],
    ) -> BTreeMap<&'static str, BTreeSet<&'static str>> {
        list.iter()
            .map(|(n, deps)| (*n, deps.iter().copied().collect()))
            .collect()
    }

    #[test]
    fn dependencies_come_first_and_ties_keep_input_order() {
        let e = edges(&[("a", &["b"]), ("b", &["c"]), ("x", &[])]);
        let order = dependency_order(&["a", "x", "b", "c"], &e).unwrap();
        assert_eq!(order, vec!["c", "b", "a", "x"]);
    }

    #[test]
    fn a_cycle_is_reported_as_a_closed_path() {
        let e = edges(&[("a", &["s"]), ("s", &["a"])]);
        let cycle = dependency_order(&["a", "s"], &e).unwrap_err();
        assert_eq!(cycle, vec!["a", "s", "a"]);
    }

    #[test]
    fn references_outside_the_nodes_are_ignored() {
        let e = edges(&[("a", &["elsewhere"])]);
        assert_eq!(dependency_order(&["a"], &e).unwrap(), vec!["a"]);
    }
}
