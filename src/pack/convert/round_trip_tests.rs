//! Round trips `model::` -> `Pack*` -> `model::` for services, api_calls and endpoints.

use std::collections::BTreeSet;

use super::*;
use crate::model::{ApiCall, EndpointDef};
use crate::pack::{PackPagination, PackParamLocation};
use std::collections::BTreeMap as Map;
use uuid::Uuid;

#[test]
fn api_call_round_trips_through_pack_shape() {
    let scope = Scope::User(Uuid::new_v4());
    let call = ApiCall {
        scope,
        slug: "call-a".parse().unwrap(),
        service_slug: "svc".parse().unwrap(),
        method: http::Method::GET,
        path_template: "/things/{id}".to_owned(),
        query_fixed: Map::new(),
        body_template: None,
        access: crate::model::Access::Read,
        idempotent: true,
        projection: None,
        pagination: crate::model::Pagination::None,
        timeout_ms: None,
        max_response_bytes: None,
        params: vec![crate::model::Param {
            name: "id".to_owned(),
            location: crate::model::ParamLocation::Path,
            ty: crate::model::ParamType::String,
            required: true,
            default: None,
            fixed: None,
            enum_values: None,
            description: None,
            position: 0,
        }],
        description: Some("fetch a thing".to_owned()),
    };
    let tags = BTreeSet::from([Tag("demo".parse().unwrap())]);
    let pack = api_call_to_pack(&call, &tags);
    assert!(matches!(pack.pagination, PackPagination::None));
    assert!(matches!(pack.params[0].location, PackParamLocation::Path));
    let back =
        api_call_from_pack(scope, call.slug.clone(), call.service_slug.clone(), &pack).unwrap();
    assert_eq!(back, call);
}

#[test]
fn endpoint_round_trips_through_pack_shape() {
    let scope = Scope::User(Uuid::new_v4());
    let endpoint = EndpointDef {
        scope,
        slug: "ep".parse().unwrap(),
        items: vec![
            crate::model::EndpointItem::Instance("crm".parse().unwrap()),
            crate::model::EndpointItem::Script("s".parse().unwrap()),
        ],
        write_ceiling: crate::model::Access::Read,
        budgets: crate::model::Budgets::default(),
        instructions: Some("hi".to_owned()),
        enabled: true,
        aliases: Map::from([(
            "renamed".to_owned(),
            crate::model::AliasTarget::Method {
                instance: "crm".parse().unwrap(),
                method: "call-a".parse().unwrap(),
            },
        )]),
    };
    let pack = endpoint_to_pack(&endpoint);
    let back = endpoint_from_pack(scope, endpoint.slug.clone(), &pack).unwrap();
    assert_eq!(back, endpoint);
}

#[test]
fn service_round_trips_through_pack_shape() {
    let scope = Scope::User(Uuid::new_v4());
    let base_url: url::Url = "https://svc.example.com/".parse().unwrap();
    let service = Service {
        scope,
        slug: "svc".parse().unwrap(),
        base_url: base_url.clone(),
        origin_allowlist: BTreeSet::from([Origin::of(&base_url).unwrap()]),
        default_headers: std::collections::BTreeMap::new(),
        timeout_ms: 5_000,
        max_concurrency: 4,
        rate_limit_per_min: Some(10),
        max_response_bytes: 1_000_000,
    };
    let pack = service_to_pack(&service);
    let back = service_from_pack(scope, service.slug.clone(), &pack).unwrap();
    assert_eq!(back, service);
}

#[test]
fn tags_round_trip_and_a_bad_one_is_refused() {
    let tags = BTreeSet::from([Tag("read".parse().unwrap()), Tag("write".parse().unwrap())]);
    let pack: BTreeSet<String> = tags.iter().map(|t| t.0.as_str().to_owned()).collect();
    assert_eq!(tags_from_pack(&pack).unwrap(), tags);
    assert!(tags_from_pack(&BTreeSet::from(["Not A Slug".to_owned()])).is_err());
}
