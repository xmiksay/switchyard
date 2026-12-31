//! `dispatch.rs`'s unit tests, split out purely to keep that file under the workspace's 400-line
//! cap — see `http/bind.rs`'s identical `#[path = "bind_tests.rs"]` split for precedent.

use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::http::{CallError, PaginateError, UrlTemplate};
use crate::model::{Access, ApiCall, Budgets, Origin, Pagination, Service};
use crate::resolve::plan::{PlannedInstance, PlannedTool, ToolTarget};
use crate::runtime::budget::BudgetAxis;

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

fn api_call(slug: &str) -> ApiCall {
    ApiCall {
        scope: crate::model::Scope::Space,
        slug: slug.parse().unwrap(),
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

fn planned(call: ApiCall, service: Service) -> PlannedApiCall {
    PlannedApiCall {
        url_template: UrlTemplate::parse(&call.path_template).unwrap(),
        origin: Origin::of(&service.base_url).unwrap(),
        api_call: call,
        service,
        projection: None,
    }
}

fn bare_plan() -> EndpointPlan {
    let instance = PlannedInstance::for_tests("crm", vec![planned(api_call("call-a"), service())]);
    EndpointPlan::for_tests("ep", vec![instance], vec![])
}

fn tool(name: &str) -> CallName {
    CallName::Tool(name.to_owned())
}

fn method(instance: &str, method: &str) -> CallName {
    CallName::Method {
        instance: instance.to_owned(),
        method: method.to_owned(),
    }
}

#[test]
fn direct_invocation_resolves_against_the_tool_set() {
    let plan = bare_plan();
    let (instance, found) = resolve(&plan, None, &tool("call-a")).expect("resolves");
    assert_eq!(found.api_call.slug.as_str(), "call-a");
    assert_eq!(instance.slug.as_str(), "crm");
}

#[test]
fn direct_invocation_of_an_unknown_name_is_not_declared() {
    let plan = bare_plan();
    let err = resolve(&plan, None, &tool("nope")).unwrap_err();
    assert!(matches!(err, DispatchError::NotDeclared { .. }));
}

#[test]
fn a_script_reaches_only_its_manifest_instances() {
    let mut plan = bare_plan();
    let script_slug: Slug = "script-a".parse().unwrap();
    plan.script_instances.insert(
        script_slug.clone(),
        BTreeSet::from(["crm".parse().unwrap()]),
    );

    let (_, found) =
        resolve(&plan, Some(&script_slug), &method("crm", "call-a")).expect("resolves");
    assert_eq!(found.api_call.slug.as_str(), "call-a");

    // A method the instance does not offer, an instance outside the manifest, and the
    // tool-name form are all not declared.
    for name in [
        method("crm", "nope"),
        method("other", "call-a"),
        tool("call-a"),
    ] {
        let err = resolve(&plan, Some(&script_slug), &name).unwrap_err();
        assert!(matches!(err, DispatchError::NotDeclared { .. }), "{name}");
    }
}

#[test]
fn a_broken_manifest_instance_is_service_deleted_for_any_method() {
    let mut plan = bare_plan();
    let script_slug: Slug = "script-a".parse().unwrap();
    plan.broken_instances.insert("gone".parse().unwrap());
    plan.script_instances.insert(
        script_slug.clone(),
        BTreeSet::from(["crm".parse().unwrap(), "gone".parse().unwrap()]),
    );
    for name in [method("gone", "call-a"), method("gone", "anything")] {
        let err = resolve(&plan, Some(&script_slug), &name).unwrap_err();
        assert!(
            matches!(&err, DispatchError::ServiceDeleted { instance } if instance == "gone"),
            "{name}: {err:?}"
        );
    }
    // Outside the manifest it stays not declared — broken-ness is no oracle.
    let other: Slug = "script-b".parse().unwrap();
    plan.script_instances
        .insert(other.clone(), BTreeSet::from(["crm".parse().unwrap()]));
    let err = resolve(&plan, Some(&other), &method("gone", "call-a")).unwrap_err();
    assert!(matches!(err, DispatchError::NotDeclared { .. }));
}

#[test]
fn a_script_without_a_manifest_entry_reaches_nothing() {
    let plan = bare_plan();
    let script_slug: Slug = "unknown-script".parse().unwrap();
    let err = resolve(&plan, Some(&script_slug), &method("crm", "call-a")).unwrap_err();
    assert!(matches!(err, DispatchError::NotDeclared { .. }));
}

#[test]
fn a_script_target_cannot_be_dispatched_directly() {
    let mut plan = bare_plan();
    plan.tools.push(PlannedTool {
        name: "script-a".to_owned(),
        input_schema: serde_json::json!({}),
        target: ToolTarget::Script("script-a".parse().unwrap()),
        budgets: Budgets::default(),
        gate: Default::default(),
    });
    let err = resolve(&plan, None, &tool("script-a")).unwrap_err();
    assert!(matches!(err, DispatchError::NotAnApiCall { .. }));
}

#[test]
fn budget_trip_classification_matches_the_two_axes_that_can_smuggle_in_as_per_item_errors() {
    let page_cap = DispatchError::Send(PaginateError::PageCapExceeded { max: 3 });
    assert_eq!(page_cap.budget_trip(), Some(BudgetAxis::Pages));

    let timeout = DispatchError::Send(PaginateError::Call(CallError::Timeout));
    assert_eq!(timeout.budget_trip(), Some(BudgetAxis::WallClock));

    let ordinary = DispatchError::Send(PaginateError::Call(CallError::Transport {
        message: "connection reset".to_owned(),
    }));
    assert_eq!(ordinary.budget_trip(), None);
}

#[test]
fn http_status_detail_truncates_on_a_char_boundary() {
    // 511 ASCII bytes, then a 2-byte 'é' straddling the 512-byte cap: a byte-index truncate
    // would panic here.
    let body = format!("{}é tail", "a".repeat(511));
    let page = CallResponse {
        status: ::http::StatusCode::BAD_REQUEST,
        headers: ::http::HeaderMap::new(),
        url: "https://api.example.test/x".parse().unwrap(),
        body: body.into_bytes(),
    };
    match http_status_error(&page) {
        DispatchError::HttpStatus { status, detail, .. } => {
            assert_eq!(status, 400);
            assert_eq!(detail, format!("{}\u{2026}", "a".repeat(511)));
        }
        other => panic!("expected HttpStatus, got {other:?}"),
    }
}

/// Roadmap 2c: a draft plan's refusals happen in name resolution — before any credential is
/// minted or any request sent.
#[test]
fn a_draft_refuses_unapproved_and_out_of_reach_instances() {
    use crate::resolve::draft::{DraftInstance, DraftPlanInfo, DraftRefusal};
    let mut write_call = api_call("call-w");
    write_call.access = Access::Write;
    let instance = PlannedInstance::for_tests(
        "crm",
        vec![
            planned(api_call("call-a"), service()),
            planned(write_call, service()),
        ],
    );
    let mut plan = EndpointPlan::for_tests("ep", vec![instance], vec![]);
    let crm: Slug = "crm".parse().unwrap();
    let mut with = |d: DraftInstance| {
        plan.draft = Some(DraftPlanInfo {
            layer: crate::model::DraftLayer {
                version: uuid::Uuid::nil(),
                author: None,
            },
            instances: BTreeMap::from([(crm.clone(), d)]),
            endpoints: BTreeMap::new(),
            commands: BTreeMap::new(),
        });
        (
            resolve(&plan, None, &tool("call-a")).map(|_| ()),
            resolve(&plan, None, &tool("call-w")).map(|_| ()),
        )
    };
    let (read, write) = with(DraftInstance::Refused(DraftRefusal::UnapprovedApplication));
    assert!(matches!(
        read,
        Err(DispatchError::UnapprovedInstance { .. })
    ));
    assert!(matches!(
        write,
        Err(DispatchError::UnapprovedInstance { .. })
    ));
    let (read, write) = with(DraftInstance::Approved {
        max_access: Some(Access::Read),
    });
    assert!(read.is_ok());
    assert!(matches!(write, Err(DispatchError::DraftCallDenied { .. })));
    let (read, _) = with(DraftInstance::Approved { max_access: None });
    assert!(matches!(read, Err(DispatchError::DraftCallDenied { .. })));
    let (read, write) = with(DraftInstance::Unapproved);
    assert!(read.is_ok() && write.is_ok());
}

fn script(slug: &str, access: Access) -> crate::model::ScriptDef {
    crate::model::ScriptDef {
        scope: crate::model::Scope::Space,
        slug: slug.parse().unwrap(),
        source: "1".to_owned(),
        params: vec![],
        instances: BTreeSet::from(["crm".parse().unwrap()]),
        endpoints: BTreeSet::new(),
        commands: BTreeSet::new(),
        agents: BTreeSet::new(),
        budgets: Budgets::default(),
        description: None,
        output_schema: serde_json::json!({}),
        access,
    }
}

/// Issue #52, rule 3: a script declared `read` reaches only the read methods of its manifest
/// instances, refused with the same `kind` as a method above the endpoint's ceiling.
#[test]
fn a_read_script_reaches_only_read_methods() {
    let mut write_call = api_call("call-w");
    write_call.access = Access::Write;
    let instance = PlannedInstance::for_tests(
        "crm",
        vec![
            planned(api_call("call-a"), service()),
            planned(write_call, service()),
        ],
    );
    let plan = EndpointPlan::for_tests(
        "ep",
        vec![instance],
        vec![
            script("reader", Access::Read),
            script("writer", Access::Write),
        ],
    );
    let (reader, writer): (Slug, Slug) = ("reader".parse().unwrap(), "writer".parse().unwrap());
    assert!(resolve(&plan, Some(&reader), &method("crm", "call-a")).is_ok());
    let err = resolve(&plan, Some(&reader), &method("crm", "call-w")).unwrap_err();
    assert!(matches!(err, DispatchError::AboveDeclaredAccess { .. }));
    assert_eq!(err.kind(), "not_declared");
    assert_eq!(
        crate::runtime::error_object::of_dispatch_error(&err)["kind"],
        "not_declared"
    );
    assert!(resolve(&plan, Some(&writer), &method("crm", "call-w")).is_ok());
}
