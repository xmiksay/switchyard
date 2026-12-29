//! Unit tests of `mod.rs`, split out to keep it under the line cap.
use super::*;

fn minimal_pack() -> Pack {
    Pack {
        version: PACK_VERSION,
        services: BTreeMap::from([(
            "svc".to_owned(),
            PackService {
                base_url: "https://svc.example.com/".to_owned(),
                origin_allowlist: BTreeSet::from(["https://svc.example.com".to_owned()]),
                default_headers: BTreeMap::new(),
                timeout_ms: 5_000,
                max_concurrency: 4,
                rate_limit_per_min: None,
                max_response_bytes: 1_000_000,
            },
        )]),
        api_calls: BTreeMap::new(),
        instances: BTreeMap::new(),
        scripts: BTreeMap::new(),
        commands: BTreeMap::new(),
        skills: Default::default(),
        agents: Default::default(),
        endpoints: BTreeMap::new(),
        legacy_tags: None,
    }
}

#[test]
fn yaml_round_trip_is_lossless() {
    let pack = minimal_pack();
    let yaml = serde_norway::to_string(&pack).expect("serializes");
    let back: Pack = serde_norway::from_str(&yaml).expect("deserializes");
    assert_eq!(pack, back);
}

#[test]
fn missing_optional_fields_default_sensibly() {
    let yaml = "version: 2\nservices: {}\n";
    let pack: Pack = serde_norway::from_str(yaml).expect("deserializes");
    assert_eq!(pack.version, 2);
    assert!(pack.api_calls.is_empty());
    assert!(pack.legacy_tags.is_none());
}

/// The specific regression Change 2 exists to prevent: an older pack's top-level
/// `auth_providers:` key must fail to parse, not silently vanish into a half-imported pack.
#[test]
fn a_top_level_auth_providers_key_is_rejected_outright() {
    let yaml = "version: 1\nservices: {}\nauth_providers: {}\n";
    let err = serde_norway::from_str::<Pack>(yaml).unwrap_err();
    assert!(err.to_string().contains("auth_providers"));
}

/// A v1 pack's script `callable` and endpoint `tag_expr` are refused, not ignored.
#[test]
fn v1_callable_and_tag_expr_are_rejected() {
    let yaml = "version: 2\nscripts:\n  s:\n    source: \"1\"\n    output_schema: {}\n    callable: {a: b}\nendpoints:\n  e:\n    tag_expr: has(x)\n";
    let pack: Pack = serde_norway::from_str(yaml).expect("parses");
    let errors = validate(&pack).unwrap_err();
    let text = format!("{errors:?}");
    assert!(
        text.contains("callable") && text.contains("tag_expr"),
        "{text}"
    );
}

#[test]
fn items_and_aliases_have_the_documented_yaml_shape() {
    let yaml = "items:\n- instance: crm\n- script: s\naliases:\n  list: {method: {instance: crm, method: list-things}}\n";
    let e: PackEndpoint = serde_norway::from_str(yaml).expect("parses");
    assert_eq!(
        e.items,
        vec![
            PackEndpointItem::Instance("crm".into()),
            PackEndpointItem::Script("s".into())
        ]
    );
    assert_eq!(
        e.aliases["list"],
        PackAliasTarget::Method {
            instance: "crm".into(),
            method: "list-things".into()
        }
    );
}

/// Issue #53: a pack carries no tags. An older pack's tag vocabulary and an api_call's or a
/// script's own `tags` parse, validate and are dropped; a written pack never has them.
#[test]
fn an_old_packs_tags_are_accepted_and_never_written() {
    let yaml = "version: 2\ntags: [crm]\nservices:\n  svc:\n    base_url: https://svc.example.com/\n    origin_allowlist: [https://svc.example.com]\n    timeout_ms: 1000\n    max_concurrency: 1\n    max_response_bytes: 1000\napi_calls:\n  c:\n    service: svc\n    method: GET\n    path_template: /x\n    access: read\n    tags: [crm]\nscripts:\n  s:\n    source: \"1\"\n    output_schema: {}\n    tags: [crm]\n";
    let pack: Pack = serde_norway::from_str(yaml).expect("parses");
    assert!(pack.legacy_tags.is_some());
    validate(&pack).expect("valid");
    let written = serde_norway::to_string(&pack).expect("writes");
    assert!(!written.contains("tags"), "{written}");
}
