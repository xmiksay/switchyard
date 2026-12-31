use super::*;

fn opts() -> WriteOpts {
    WriteOpts {
        ttl_ms: None,
        mode: StateMode::Value,
    }
}

fn set(ns: &str, key: &str, value: Value) -> StateOp {
    StateOp::Set {
        ns: ns.into(),
        key: key.into(),
        value,
        opts: opts(),
    }
}

fn kind(err: Value) -> String {
    err["kind"].as_str().unwrap_or_default().to_owned()
}

#[test]
fn names_must_be_non_empty_and_bounded() {
    let limits = StateLimits::default();
    assert!(validate(&set("ns", "k", json!(1)), &limits).is_ok());
    assert_eq!(
        kind(validate(&set("", "k", json!(1)), &limits).unwrap_err()),
        "invalid_argument"
    );
    let long = "k".repeat(MAX_NAME_BYTES + 1);
    assert_eq!(
        kind(validate(&set("ns", &long, json!(1)), &limits).unwrap_err()),
        "invalid_argument"
    );
}

#[test]
fn values_over_the_limit_are_refused() {
    let limits = StateLimits {
        max_value_bytes: 10,
        ..StateLimits::default()
    };
    assert!(validate(&set("ns", "k", json!("short")), &limits).is_ok());
    let err = validate(&set("ns", "k", json!("x".repeat(9))), &limits).unwrap_err();
    assert_eq!(kind(err), "value_too_large");
}

#[test]
fn ttl_and_expected_version_must_be_sane() {
    let limits = StateLimits::default();
    let op = StateOp::Set {
        ns: "ns".into(),
        key: "k".into(),
        value: json!(1),
        opts: WriteOpts {
            ttl_ms: Some(0),
            mode: StateMode::Value,
        },
    };
    assert_eq!(
        kind(validate(&op, &limits).unwrap_err()),
        "invalid_argument"
    );
    let with_ttl = |ttl_ms| StateOp::Set {
        ns: "ns".into(),
        key: "k".into(),
        value: json!(1),
        opts: WriteOpts {
            ttl_ms: Some(ttl_ms),
            mode: StateMode::Value,
        },
    };
    assert!(validate(&with_ttl(MAX_TTL_MS), &limits).is_ok());
    for too_long in [MAX_TTL_MS + 1, i64::MAX] {
        assert_eq!(
            kind(validate(&with_ttl(too_long), &limits).unwrap_err()),
            "invalid_argument"
        );
    }
    let op = StateOp::Cas {
        ns: "ns".into(),
        key: "k".into(),
        expected: -1,
        value: json!(1),
        opts: opts(),
    };
    assert_eq!(
        kind(validate(&op, &limits).unwrap_err()),
        "invalid_argument"
    );
}

#[test]
fn hash_mode_needs_a_string() {
    assert!(to_write(json!("pin"), StateMode::Hash).is_ok());
    assert_eq!(
        kind(to_write(json!(1234), StateMode::Hash).unwrap_err()),
        "invalid_argument"
    );
    let hashed = |value: Value| StateOp::Set {
        ns: "ns".into(),
        key: "k".into(),
        value,
        opts: WriteOpts {
            ttl_ms: None,
            mode: StateMode::Hash,
        },
    };
    let limits = StateLimits::default();
    assert!(validate(&hashed(json!("pin")), &limits).is_ok());
    assert_eq!(
        kind(validate(&hashed(json!(1234)), &limits).unwrap_err()),
        "invalid_argument"
    );
}

#[test]
fn only_compares_and_hash_mode_writes_need_argon2() {
    let hashed = StateOp::Cas {
        ns: "ns".into(),
        key: "k".into(),
        expected: 0,
        value: json!("pin"),
        opts: WriteOpts {
            ttl_ms: None,
            mode: StateMode::Hash,
        },
    };
    let compare = StateOp::Compare {
        ns: "ns".into(),
        key: "k".into(),
        candidate: "pin".into(),
    };
    let get = StateOp::Get {
        ns: "ns".into(),
        key: "k".into(),
    };
    assert!(needs_argon2(&hashed));
    assert!(needs_argon2(&compare));
    assert!(!needs_argon2(&set("ns", "k", json!("pin"))));
    assert!(!needs_argon2(&get));
}

#[tokio::test]
async fn without_a_store_every_operation_is_unavailable() {
    let meter = BudgetMeter::new(crate::model::Budgets::default());
    let host = StateHost::new(None, &meter);
    match host
        .service(StateOp::Get {
            ns: "a".into(),
            key: "b".into(),
        })
        .await
    {
        BridgeReply::Refused(e) => assert_eq!(kind(e), "state_unavailable"),
        _ => panic!("expected a refusal"),
    }
}

#[test]
fn a_gone_draft_layer_is_its_own_refusal_and_other_store_errors_stay_internal() {
    use crate::store::StoreError;
    assert_eq!(
        kind(internal(StoreError::DraftLayerGone)),
        "draft_layer_gone"
    );
    assert_eq!(kind(internal(StoreError::NotFound)), "internal");
    assert_eq!(kind(internal(StoreError::Db)), "internal");
}

#[test]
fn debug_never_prints_a_value_or_candidate() {
    let secret = "hunter2-plaintext";
    let hash = WriteOpts {
        ttl_ms: Some(1000),
        mode: StateMode::Hash,
    };
    let ops = [
        StateOp::Set {
            ns: "ns".into(),
            key: "k".into(),
            value: json!(secret),
            opts: hash.clone(),
        },
        StateOp::Cas {
            ns: "ns".into(),
            key: "k".into(),
            expected: 7,
            value: json!({ "nested": secret }),
            opts: hash,
        },
        StateOp::Compare {
            ns: "ns".into(),
            key: "k".into(),
            candidate: secret.into(),
        },
    ];
    for op in &ops {
        let shown = format!("{op:?} {op:#?}");
        assert!(!shown.contains(secret), "{shown}");
        assert!(shown.contains("***") && shown.contains("\"k\""), "{shown}");
    }
    assert!(format!("{:?}", ops[1]).contains("expected: 7"));
}
