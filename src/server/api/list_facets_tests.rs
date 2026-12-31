use serde_json::json;

use super::*;
use crate::server::api::list_query::{Facet, Order, SCOPE};

const SPEC: ListSpec = ListSpec {
    tags: true,
    text: true,
    facets: &[
        SCOPE,
        Facet::free("model"),
        Facet::picker("partition"),
        Facet::free("service"),
    ],
    sorts: &["slug"],
    default_sort: "slug",
    default_order: Order::Asc,
};

fn message(e: ApiError) -> String {
    match e {
        ApiError::BadRequest(m) => m,
        other => panic!("expected a 400, got {other:?}"),
    }
}

#[test]
fn only_an_open_valued_facet_has_values() {
    for field in ["scope", "partition", "colour", "q"] {
        let m = message(prepare(&SPEC, Params::Raw(None), field).unwrap_err());
        assert!(m.contains("model|service"), "{field}: {m}");
    }
}

#[test]
fn the_facet_drops_its_own_filter_and_keeps_the_others() {
    let raw = "model=opus&service=crm&scope=space&q=Mail&tag=a&offset=50&limit=5&sort=slug";
    let (key, q) = prepare(&SPEC, Params::Raw(Some(raw)), "model").unwrap();
    assert_eq!(key, "model");
    assert!(q.values("model").is_none());
    assert!(q.values("service").is_some() && q.values("scope").is_some());
    assert_eq!(q.terms, vec!["mail"]);
    assert_eq!(q.tags.len(), 1);
    assert_eq!((q.offset, q.limit), (0, u64::MAX));
    assert!(q.count_only, "a facet count neither sorts nor reads tags");
    let args = json!({"service": ["crm", "mail"], "model": "x"});
    let (_, q) = prepare(&SPEC, Params::Args(&args), "service").unwrap();
    assert!(q.values("service").is_none() && q.values("model").is_some());
}

#[test]
fn a_malformed_list_query_is_still_refused() {
    let m = message(prepare(&SPEC, Params::Raw(Some("scope=global")), "model").unwrap_err());
    assert!(m.contains("space|personal"), "{m}");
}

#[test]
fn values_go_most_frequent_first_then_by_value() {
    let v = top(
        "model",
        [
            ("b".to_owned(), 2),
            ("c".to_owned(), 5),
            ("a".to_owned(), 2),
        ],
    );
    let got: Vec<(&str, u64)> = v
        .values
        .iter()
        .map(|c| (c.value.as_str(), c.count))
        .collect();
    assert_eq!(got, [("c", 5), ("a", 2), ("b", 2)]);
    assert!(!v.truncated);
}

#[test]
fn at_most_the_top_values_and_truncated_says_so() {
    let many = (0..=TOP).map(|i| (format!("v{i:03}"), 1));
    let v = top("model", many);
    assert_eq!(v.values.len(), TOP);
    assert!(v.truncated);
    assert_eq!(v.values[0].value, "v000");
}

#[test]
fn a_row_counts_once_per_value() {
    let rows = vec![
        vec!["a".to_owned(), "a".to_owned(), "b".to_owned()],
        vec!["a".to_owned()],
        vec![],
    ];
    let v = count_rows("author", rows);
    let got: Vec<(&str, u64)> = v
        .values
        .iter()
        .map(|c| (c.value.as_str(), c.count))
        .collect();
    assert_eq!(got, [("a", 2), ("b", 1)]);
    assert_eq!(v.field, "author");
}

#[test]
fn the_lists_with_facet_values_are_the_ones_values_as_answers() {
    // `values_as` has a match arm for each; a list that gains an open-valued facet fails here
    // until it gets one.
    let names: Vec<&str> = lists().map(|(name, _)| name).collect();
    assert_eq!(
        names,
        [
            "agents",
            "api_calls",
            "changes",
            "grants",
            "instances",
            "runs",
            "schedules",
            "state"
        ]
    );
    assert!(spec_of("services").is_none() && spec_of("nope").is_none());
    assert_eq!(spec_of("runs").map(open_facets), Some(vec!["endpoint"]));
}
