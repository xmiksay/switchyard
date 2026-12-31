use super::*;
use serde_json::json;

#[test]
fn an_address_refuses_a_misspelled_partition() {
    let typo = json!({"partiton": "personal", "namespace": "n", "key": "k"});
    assert!(serde_json::from_value::<EntryAddr>(typo.clone()).is_err());
    assert!(serde_json::from_value::<StateDelete>(typo).is_err());
    let ok = json!({"namespace": "n", "key": "k", "expected_version": 2});
    let d = serde_json::from_value::<StateDelete>(ok).map(|d| d.expected_version);
    assert_eq!(d.ok(), Some(Some(2)));
}

#[test]
fn an_address_refuses_an_empty_or_null_partition() {
    for blank in [json!(""), json!(null)] {
        let args = json!({"partition": blank, "namespace": "n", "key": "k"});
        let err = serde_json::from_value::<EntryAddr>(args.clone()).map(|_| ());
        assert!(
            err.as_ref()
                .is_err_and(|e| e.to_string().contains(BLANK_PARTITION)),
            "{err:?}"
        );
        assert!(serde_json::from_value::<StateDelete>(args).is_err());
    }
    let absent = serde_json::from_value::<EntryAddr>(json!({"namespace": "n", "key": "k"}));
    assert_eq!(
        absent.ok().map(|a| a.partition),
        Some(None),
        "absent: the space"
    );
}

#[test]
fn a_blank_list_partition_is_found_in_a_query_and_in_arguments() {
    assert!(blank_in_query(Some("partition=&q=x")));
    assert!(blank_in_query(Some("partition=space&partition=")));
    assert!(!blank_in_query(Some("partition=space")));
    assert!(!blank_in_query(None));
    for args in [
        json!({"partition": ""}),
        json!({"partition": null}),
        json!({"partition": []}),
        json!({"partition": ["space", null]}),
    ] {
        assert!(blank_in_args(&args), "{args}");
    }
    assert!(!blank_in_args(&json!({"partition": "personal"})));
    assert!(!blank_in_args(&json!({})));
}

#[test]
fn a_retime_tells_an_absent_ttl_from_a_null_one() {
    let parse = |v: Value| serde_json::from_value::<StateRetime>(v).map(|r| r.ttl_ms);
    assert_eq!(parse(json!({})).ok(), Some(None));
    assert_eq!(parse(json!({"ttl_ms": null})).ok(), Some(Some(None)));
    assert_eq!(parse(json!({"ttl_ms": 5})).ok(), Some(Some(Some(5))));
}

#[test]
fn a_hash_plaintext_never_shows_in_debug_or_in_an_error() {
    let set: StateSet = serde_json::from_value(json!({"hash": "s3cret-pin-4711"}))
        .unwrap_or_else(|e| panic!("a string hash parses: {e}"));
    assert_eq!(
        set.hash.as_ref().map(|p| p.0.as_str()),
        Some("s3cret-pin-4711")
    );
    let shown = format!("{set:?}");
    assert!(!shown.contains("s3cret-pin-4711"), "{shown}");
    assert!(shown.contains("***"), "{shown}");

    for wrong in [
        json!(4711_4711),
        json!(["s3cret-pin-4711"]),
        json!({"pin": "s3cret-pin-4711"}),
    ] {
        let err = serde_json::from_value::<StateSet>(json!({"hash": wrong.clone()}))
            .map(|_| ())
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        assert!(err.contains("hash: expected a string"), "{err}");
        assert!(!err.contains("4711"), "the input is never echoed: {err}");
    }
    let null = serde_json::from_value::<StateSet>(json!({"hash": null, "value": 1}));
    assert!(null.is_ok_and(|s| s.hash.is_none()), "null is no hash");
}

#[test]
fn expected_version_zero_is_only_for_a_set() {
    assert!(check_expected(None, Guarded::Set).is_ok());
    assert!(check_expected(None, Guarded::Existing).is_ok());
    assert!(check_expected(Some(0), Guarded::Set).is_ok());
    assert!(check_expected(Some(7), Guarded::Set).is_ok());
    assert!(check_expected(Some(-1), Guarded::Set).is_err());
    assert!(check_expected(Some(1), Guarded::Existing).is_ok());
    for bad in [0, -1] {
        let err = check_expected(Some(bad), Guarded::Existing);
        assert!(err.is_err_and(|m| m.contains("≥ 1")), "{bad}");
    }
}
