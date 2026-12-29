//! `check_cycles` / `definition_order` (roadmap 2d, approvals.md "Rozhodnutí 2d": a cycle refuses
//! a pack with 422): endpoints nesting each other, or calling each other through a script.

use std::collections::BTreeSet;

use super::tests::empty_pack;
use super::*;
use crate::pack::{PackEndpoint, PackEndpointItem, PackScript};

fn endpoint(items: Vec<PackEndpointItem>) -> PackEndpoint {
    PackEndpoint {
        items,
        write_ceiling: "read".into(),
        budgets: Default::default(),
        instructions: None,
        enabled: true,
        aliases: Default::default(),
        v1: Default::default(),
    }
}

fn script(endpoints: &[&str]) -> PackScript {
    PackScript {
        // Listed by read endpoints (issue #52).
        access: "read".to_owned(),
        output_schema: serde_json::json!({}),
        kind: "rune".to_owned(),
        source: "()".to_owned(),
        params: Vec::new(),
        instances: BTreeSet::new(),
        endpoints: endpoints.iter().map(|e| (*e).to_owned()).collect(),
        commands: BTreeSet::new(),
        agents: Default::default(),
        budgets: Default::default(),
        description: None,
        tags: BTreeSet::new(),
        v1: Default::default(),
    }
}

fn nests(e: &str) -> PackEndpointItem {
    PackEndpointItem::Endpoint(e.to_owned())
}

fn assert_cycle(pack: &Pack) {
    let errors = validate(pack).unwrap_err();
    assert!(
        errors.iter().any(|e| matches!(
            e,
            ValidationError::Endpoint { message, .. } if message.contains("cycle")
        )),
        "{errors:?}"
    );
    assert!(definition_order(pack).is_err());
}

#[test]
fn endpoints_nesting_each_other_are_a_cycle() {
    let mut pack = empty_pack();
    pack.endpoints
        .insert("a".to_owned(), endpoint(vec![nests("b")]));
    pack.endpoints
        .insert("b".to_owned(), endpoint(vec![nests("a")]));
    assert_cycle(&pack);
}

#[test]
fn an_endpoint_calling_itself_through_a_script_is_a_cycle() {
    let mut pack = empty_pack();
    pack.scripts.insert("s".to_owned(), script(&["a"]));
    pack.endpoints.insert(
        "a".to_owned(),
        endpoint(vec![PackEndpointItem::Script("s".to_owned())]),
    );
    assert_cycle(&pack);
}

#[test]
fn an_acyclic_pack_comes_out_in_dependency_order() {
    let mut pack = empty_pack();
    // `a` sorts before `b` and `c`, yet nests both; `c` reaches `b` through script `s`.
    pack.endpoints
        .insert("a".to_owned(), endpoint(vec![nests("b"), nests("c")]));
    pack.endpoints.insert("b".to_owned(), endpoint(Vec::new()));
    pack.endpoints.insert(
        "c".to_owned(),
        endpoint(vec![PackEndpointItem::Script("s".to_owned())]),
    );
    pack.scripts.insert("s".to_owned(), script(&["b"]));
    assert!(validate(&pack).is_ok(), "{:?}", validate(&pack));
    let order = definition_order(&pack).expect("no cycle");
    let at = |n: &str| order.iter().position(|o| o == n).expect(n);
    assert!(at("endpoint:b") < at("script:s"), "{order:?}");
    assert!(at("script:s") < at("endpoint:c"), "{order:?}");
    assert!(at("endpoint:c") < at("endpoint:a"), "{order:?}");
    assert!(at("endpoint:b") < at("endpoint:a"), "{order:?}");
}
