//! Unit tests for `items.rs` — split out purely to keep that file under the workspace's
//! 400-line cap, mirroring `http/bind.rs`'s identical `#[path = "bind_tests.rs"]` split.

use std::collections::BTreeMap;

use super::super::tests::{empty_pack, service};
use super::*;
use crate::pack::{PackParam, PackParamLocation};

#[test]
fn reports_every_failure_at_once() {
    let mut pack = empty_pack();
    pack.services.insert("svc".to_owned(), service());
    // Two independent problems: an unknown service reference, and a script naming a
    // nonexistent api_call.
    pack.api_calls.insert(
        "call-a".to_owned(),
        PackApiCall {
            service: "does-not-exist".to_owned(),
            method: "GET".to_owned(),
            path_template: "/things".to_owned(),
            query_fixed: BTreeMap::new(),
            body_template: None,
            access: "read".to_owned(),
            idempotent: true,
            projection: None,
            pagination: PackPagination::None,
            timeout_ms: None,
            max_response_bytes: None,
            params: Vec::new(),
            tags: BTreeSet::new(),
            description: None,
        },
    );
    pack.scripts.insert(
        "script-a".to_owned(),
        PackScript {
            access: "write".to_owned(),
            output_schema: serde_json::json!({}),
            kind: "rune".to_owned(),
            source: "()".to_owned(),
            params: Vec::new(),
            instances: BTreeSet::from(["no-such-instance".to_owned()]),
            endpoints: BTreeSet::new(),
            commands: BTreeSet::new(),
            agents: Default::default(),
            budgets: Default::default(),
            description: None,
            tags: BTreeSet::new(),
            v1: Default::default(),
        },
    );

    let errors = crate::pack::validate(&pack).unwrap_err();
    assert!(
        errors.len() >= 2,
        "expected at least two failures, got {errors:?}"
    );
    assert!(
        errors
            .iter()
            .any(|e| matches!(e, ValidationError::ApiCall { .. }))
    );
    assert!(
        errors
            .iter()
            .any(|e| matches!(e, ValidationError::Script { .. }))
    );
}

#[test]
fn fixed_param_shape_matches_url_template() {
    let mut pack = empty_pack();
    pack.services.insert("svc".to_owned(), service());
    pack.api_calls.insert(
        "call-a".to_owned(),
        PackApiCall {
            service: "svc".to_owned(),
            method: "GET".to_owned(),
            path_template: "/items/{id}".to_owned(),
            query_fixed: BTreeMap::new(),
            body_template: None,
            access: "read".to_owned(),
            idempotent: true,
            projection: None,
            pagination: PackPagination::None,
            timeout_ms: None,
            max_response_bytes: None,
            // Missing the `id` path param entirely.
            params: vec![PackParam {
                name: "format".to_owned(),
                location: PackParamLocation::Query,
                ty: "string".to_owned(),
                required: false,
                default: None,
                fixed: Some(serde_json::json!("json")),
                enum_values: None,
                description: None,
                position: 0,
            }],
            tags: BTreeSet::new(),
            description: None,
        },
    );
    let errors = crate::pack::validate(&pack).unwrap_err();
    assert!(
            errors
                .iter()
                .any(|e| matches!(e, ValidationError::ApiCall { message, .. } if message.contains("placeholders")))
        );
}

/// The publish-time half of I3's `HEADER_PARAM_ALLOWLIST` check: a disallowed header
/// param name (`Authorization`, chief among them) must fail `pack::validate`, not merely
/// `http::bind` at dispatch time — everything else in this system validates at publish
/// time precisely so a definition cannot be saved broken.
#[test]
fn a_header_param_named_authorization_is_rejected_at_validate_time() {
    let mut pack = empty_pack();
    pack.services.insert("svc".to_owned(), service());
    pack.api_calls.insert(
        "call-a".to_owned(),
        PackApiCall {
            service: "svc".to_owned(),
            method: "GET".to_owned(),
            path_template: "/things".to_owned(),
            query_fixed: BTreeMap::new(),
            body_template: None,
            access: "read".to_owned(),
            idempotent: true,
            projection: None,
            pagination: PackPagination::None,
            timeout_ms: None,
            max_response_bytes: None,
            params: vec![PackParam {
                name: "Authorization".to_owned(),
                location: PackParamLocation::Header,
                ty: "string".to_owned(),
                required: false,
                default: None,
                fixed: None,
                enum_values: None,
                description: None,
                position: 0,
            }],
            tags: BTreeSet::new(),
            description: None,
        },
    );
    let errors = crate::pack::validate(&pack).unwrap_err();
    assert!(
            errors.iter().any(
                |e| matches!(e, ValidationError::ApiCall { message, .. } if message.contains("Authorization") && message.contains("allowlist"))
            ),
            "expected a header-allowlist failure naming Authorization, got {errors:?}"
        );
}

/// The mirror-image case: an allowlisted header name must not be rejected.
#[test]
fn a_header_param_using_an_allowed_name_passes() {
    let mut pack = empty_pack();
    pack.services.insert("svc".to_owned(), service());
    pack.api_calls.insert(
        "call-a".to_owned(),
        PackApiCall {
            service: "svc".to_owned(),
            method: "GET".to_owned(),
            path_template: "/things".to_owned(),
            query_fixed: BTreeMap::new(),
            body_template: None,
            access: "read".to_owned(),
            idempotent: true,
            projection: None,
            pagination: PackPagination::None,
            timeout_ms: None,
            max_response_bytes: None,
            params: vec![PackParam {
                name: "X-Request-Id".to_owned(),
                location: PackParamLocation::Header,
                ty: "string".to_owned(),
                required: false,
                default: None,
                fixed: None,
                enum_values: None,
                description: None,
                position: 0,
            }],
            tags: BTreeSet::new(),
            description: None,
        },
    );
    assert!(crate::pack::validate(&pack).is_ok());
}

/// Roadmap 2c: a package has a `kind`; only `rune` exists today.
#[test]
fn a_script_kind_other_than_rune_is_refused() {
    let mut pack = empty_pack();
    let mut script: PackScript = serde_norway::from_str("source: '1'\noutput_schema: {}\n")
        .expect("a minimal script parses");
    assert_eq!(script.kind, "rune", "kind defaults to rune");
    script.kind = "yaml".to_owned();
    pack.scripts.insert("s".to_owned(), script);
    let errors = crate::pack::validate(&pack).unwrap_err();
    assert!(format!("{errors:?}").contains("kind"), "{errors:?}");
}

/// Fáze 11: `output_schema` is mandatory — a script without one does not parse — and it must be a
/// valid schema.
#[test]
fn a_script_output_schema_is_required_and_checked() {
    let missing = serde_norway::from_str::<PackScript>("source: '1'\n");
    assert!(
        missing.is_err_and(|e| e.to_string().contains("output_schema")),
        "a script without output_schema must not parse"
    );
    let script: PackScript = serde_norway::from_str("source: '1'\noutput_schema: {}\n")
        .expect("a minimal script parses");

    let mut pack = empty_pack();
    let mut bad = script.clone();
    bad.output_schema = serde_json::json!({"type": "nonsense"});
    pack.scripts.insert("s".to_owned(), bad);
    let errors = crate::pack::validate(&pack).unwrap_err();
    assert!(
        format!("{errors:?}").contains("output_schema"),
        "{errors:?}"
    );

    let mut good = script;
    good.output_schema = serde_json::json!({"type": "object"});
    pack.scripts.insert("s".to_owned(), good);
    assert!(crate::pack::validate(&pack).is_ok());
}
