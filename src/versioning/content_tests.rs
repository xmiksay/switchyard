//! Unit tests of `content.rs`, split out to keep it under the line cap.
use super::*;
use serde_json::json;

#[test]
fn instance_refs_name_its_service_and_authorization() {
    let c = Content::parse(
        ObjectKind::Instance,
        &json!({"service": "crm", "authorization": "crm-app",
                "bound_origin": "https://crm.example.com"}),
    )
    .unwrap();
    let refs = c.refs();
    assert!(refs.contains(&(ObjectKind::Service, "crm".parse().unwrap())));
    assert!(refs.contains(&(ObjectKind::Authorization, "crm-app".parse().unwrap())));
}

#[test]
fn endpoint_refs_cover_items_and_aliases() {
    let c = Content::parse(
        ObjectKind::Endpoint,
        &json!({"items": [{"instance": "a"}, {"script": "s"}],
                "aliases": {"x": {"method": {"instance": "b", "method": "m"}}}}),
    )
    .unwrap();
    let refs: Vec<_> = c
        .refs()
        .into_iter()
        .map(|(k, s)| (k, s.into_string()))
        .collect();
    assert_eq!(
        refs,
        vec![
            (ObjectKind::Instance, "a".into()),
            (ObjectKind::Instance, "b".into()),
            (ObjectKind::Script, "s".into())
        ]
    );
}

#[test]
fn content_round_trips_through_its_canonical_json() {
    let v = json!({"kind": "token", "flow": null, "app": null,
                   "header_name": "Authorization", "value_template": "Bearer {token}"});
    let c = Content::parse(ObjectKind::Authorization, &v).unwrap();
    assert_eq!(c.to_value().unwrap(), v);
    assert!(c.refs().is_empty());
}
