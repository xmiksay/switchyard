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

#[test]
fn same_content_ignores_only_the_old_tags() {
    let svc = json!({"base_url": "https://a.example", "api_calls": {"c": {"method": "GET"}}});
    let mut aged = svc.clone();
    aged["api_calls"]["c"]["tags"] = json!([]);
    assert!(same_content(ObjectKind::Service, &aged, &svc));
    aged["api_calls"]["c"]["tags"] = json!(["legacy"]);
    assert!(same_content(ObjectKind::Service, &svc, &aged));
    let mut moved = svc.clone();
    moved["api_calls"]["c"]["method"] = json!("POST");
    assert!(!same_content(ObjectKind::Service, &aged, &moved));

    let script = json!({"source": "1"});
    let aged = json!({"source": "1", "tags": ["legacy"]});
    assert!(same_content(ObjectKind::Script, &aged, &script));
    assert!(!same_content(
        ObjectKind::Script,
        &aged,
        &json!({"source": "2"})
    ));
    // Only the kinds that ever carried `tags`.
    let ep = json!({"items": []});
    let tagged = json!({"items": [], "tags": []});
    assert!(!same_content(ObjectKind::Endpoint, &ep, &tagged));
}
