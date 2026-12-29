use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::http::UrlTemplate;
use crate::model::{Access, ApiCall, Budgets, Origin, Pagination, ScriptDef, Service, Slug};
use crate::resolve::plan::PlannedApiCall;
use crate::resolve::plan::PlannedInstance;

fn service() -> Service {
    let base_url: url::Url = "https://svc.example.com/".parse().unwrap();
    Service {
        scope: crate::model::Scope::Space,
        slug: "svc".parse().unwrap(),
        base_url: base_url.clone(),
        origin_allowlist: BTreeSet::from([Origin::of(&base_url).unwrap()]),
        default_headers: BTreeMap::new(),
        timeout_ms: 5_000,
        max_concurrency: 4,
        rate_limit_per_min: None,
        max_response_bytes: 1_000_000,
    }
}

fn api_call() -> ApiCall {
    ApiCall {
        scope: crate::model::Scope::Space,
        slug: "call-a".parse().unwrap(),
        service_slug: "svc".parse().unwrap(),
        method: http::Method::GET,
        path_template: "/things".to_owned(),
        query_fixed: BTreeMap::new(),
        body_template: None,
        access: Access::Read,
        idempotent: true,
        projection: None,
        pagination: Pagination::None,
        timeout_ms: None,
        max_response_bytes: None,
        params: vec![],
        description: None,
    }
}

fn plan_with_api_call() -> (EndpointPlan, PlannedTool) {
    let svc = service();
    let call = api_call();
    let planned = PlannedApiCall {
        url_template: UrlTemplate::parse(&call.path_template).unwrap(),
        origin: Origin::of(&svc.base_url).unwrap(),
        api_call: call.clone(),
        service: svc,
        projection: None,
    };
    let plan = EndpointPlan::for_tests(
        "ep",
        vec![PlannedInstance::for_tests("crm", vec![planned])],
        vec![],
    );
    let tool = plan.tools[0].clone();
    (plan, tool)
}

#[test]
fn api_call_snapshot_carries_the_full_compiled_slice() {
    let (plan, tool) = plan_with_api_call();
    let snapshot = build_snapshot(&plan, &tool);
    assert_eq!(snapshot["kind"], json!("api_call"));
    assert_eq!(snapshot["api_call"]["slug"], json!("call-a"));
    assert_eq!(snapshot["service"]["slug"], json!("svc"));
    assert!(snapshot["budgets"].is_object());
}

#[test]
fn no_field_in_a_service_snapshot_can_ever_be_a_credential_value() {
    // Structural check: the slice only ever reads fields `Service` actually has, and that
    // type has no credential-shaped field to begin with (I4) — this test pins the *set* of
    // keys emitted, so a future field addition to `Service` can't silently start leaking
    // through here unnoticed.
    let snapshot = slice::service(&service());
    let keys: BTreeSet<&str> = snapshot
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        BTreeSet::from([
            "slug",
            "base_url",
            "origin_allowlist",
            "default_headers",
            "timeout_ms",
            "max_concurrency",
            "max_response_bytes",
        ])
    );
}

#[test]
fn script_snapshot_includes_its_manifest_instances_and_their_methods() {
    let svc = service();
    let call = api_call();
    let planned = PlannedApiCall {
        url_template: UrlTemplate::parse(&call.path_template).unwrap(),
        origin: Origin::of(&svc.base_url).unwrap(),
        api_call: call.clone(),
        service: svc,
        projection: None,
    };
    let script_slug: Slug = "script-a".parse().unwrap();
    let script = ScriptDef {
        access: crate::model::Access::Write,
        output_schema: serde_json::json!({}),
        scope: crate::model::Scope::Space,
        slug: script_slug.clone(),
        source: "()".to_owned(),
        params: vec![],
        instances: BTreeSet::from(["crm".parse().unwrap()]),
        budgets: Budgets::default(),
        description: None,
        endpoints: Default::default(),
        commands: Default::default(),
        agents: Default::default(),
    };
    let plan = EndpointPlan::for_tests(
        "ep",
        vec![PlannedInstance::for_tests("crm", vec![planned])],
        vec![script],
    );
    let tool = plan.tool("script-a").unwrap().clone();

    let snapshot = build_snapshot(&plan, &tool);
    assert_eq!(snapshot["kind"], json!("script"));
    assert_eq!(snapshot["script"]["slug"], json!("script-a"));
    assert_eq!(
        snapshot["instances"]["crm"]["methods"]["call-a"]["slug"],
        json!("call-a")
    );
    assert_eq!(snapshot["instances"]["crm"]["auth"]["kind"], json!("none"));
}
