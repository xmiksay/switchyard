//! `POST /api/api_calls/{slug}/test` and `POST /api/scripts/{slug}/test`: run a definition for real
//! against `tests/fixture::Fixture` — raw and projected output side by side, the per-call
//! breakdown, and a failing script's line number.

use crate::api_support;
use crate::common;
use crate::fixture;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use switchyard::model::{
    Access, ApiCall, Budgets, Cardinality, EndpointDef, EndpointItem, Origin, Pagination, Param,
    ParamLocation, ParamType, Projection, ProjectionField, Scope, ScriptDef, Service, Slug, Tag,
};
use switchyard::store::Stores;
use uuid::Uuid;

use api_support::{admin, setup};
use fixture::{Behavior, Fixture};

fn slug(s: &str) -> Slug {
    s.parse().expect("valid slug")
}

async fn seed_service(
    stores: &Stores,
    owner_id: Uuid,
    name: &str,
    fixture: &Fixture,
) -> Result<Slug> {
    let base_url = fixture.base_url();
    let service = Service {
        scope: Scope::User(owner_id),
        slug: slug(name),
        base_url: base_url.clone(),
        origin_allowlist: BTreeSet::from([Origin::of(&base_url)?]),
        default_headers: BTreeMap::new(),
        timeout_ms: 5_000,
        max_concurrency: 4,
        rate_limit_per_min: None,
        max_response_bytes: 1_000_000,
    };
    stores.service().create(&service).await?;
    common::instance_for(stores, &service).await?;
    Ok(service.slug)
}

fn get_item_call(owner_id: Uuid, service_slug: &Slug) -> ApiCall {
    ApiCall {
        scope: Scope::User(owner_id),
        slug: slug("get-item"),
        service_slug: service_slug.clone(),
        method: http::Method::GET,
        path_template: "/items/{id}".to_owned(),
        query_fixed: BTreeMap::new(),
        body_template: None,
        access: Access::Read,
        idempotent: true,
        projection: Some(Projection {
            fields: vec![
                ProjectionField {
                    name: "id".to_owned(),
                    path: "$.id".to_owned(),
                    cardinality: Cardinality::One,
                    coerce: None,
                },
                ProjectionField {
                    name: "title".to_owned(),
                    path: "$.title".to_owned(),
                    cardinality: Cardinality::One,
                    coerce: None,
                },
            ],
        }),
        pagination: Pagination::None,
        timeout_ms: None,
        max_response_bytes: None,
        params: vec![Param {
            name: "id".to_owned(),
            location: ParamLocation::Path,
            ty: ParamType::String,
            required: true,
            default: None,
            fixed: None,
            enum_values: None,
            description: None,
            position: 0,
        }],
        description: Some("fetch one item".to_owned()),
    }
}

fn list_items_call(owner_id: Uuid, service_slug: &Slug) -> ApiCall {
    ApiCall {
        scope: Scope::User(owner_id),
        slug: slug("list-items"),
        service_slug: service_slug.clone(),
        method: http::Method::GET,
        path_template: "/items".to_owned(),
        query_fixed: BTreeMap::new(),
        body_template: None,
        access: Access::Read,
        idempotent: true,
        projection: None,
        pagination: Pagination::None,
        timeout_ms: None,
        max_response_bytes: None,
        params: Vec::new(),
        description: Some("list items".to_owned()),
    }
}

const SUMMARY_SCRIPT_SOURCE: &str = r#"
let listing = api("svc-script-run-inst", "list-items", #{}).await?;
let items = listing["items"];
if items.len() == 0 {
    #{ "count": 0, "first": () }
} else {
    let first_id = items[0]["id"];
    let detail = api("svc-script-run-inst", "get-item", #{ "id": first_id }).await?;
    #{ "count": items.len(), "first": detail }
}
"#;

#[tokio::test]
async fn api_call_test_run_returns_raw_and_projected_side_by_side_and_writes_a_run() -> Result<()> {
    let h = setup().await?;
    let fixture = Fixture::start().await;
    fixture.set(
        "/items/1",
        Behavior::Json(
            json!({"id": "1", "title": "One", "internal_note": "dropped by projection"}),
        ),
    );

    let service_slug = seed_service(&h.stores, h.admin_id, "svc-test-run", &fixture).await?;
    h.stores
        .api_call()
        .create(
            &get_item_call(h.admin_id, &service_slug),
            &BTreeSet::from([Tag(slug("tr"))]),
        )
        .await?;
    h.stores
        .endpoint()
        .create(&EndpointDef {
            scope: h.admin_scope(),
            slug: slug("ep-test-run"),
            items: vec![EndpointItem::Instance(common::inst(&service_slug))],
            write_ceiling: Access::Read,
            budgets: Budgets::default(),
            instructions: None,
            enabled: true,
            aliases: BTreeMap::new(),
        })
        .await?;

    let (status, body) = admin(
        &h,
        Method::POST,
        "/api/api_calls/get-item/test",
        Some(json!({"args": {"id": "1"}, "endpoint": "ep-test-run", "include_raw": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body:?}");
    assert_eq!(body["status"], json!("succeeded"));
    assert_eq!(body["outcome"], json!("ok"));
    assert_eq!(body["projected"], json!({"id": "1", "title": "One"}));
    assert_eq!(
        body["raw"],
        json!({"id": "1", "title": "One", "internal_note": "dropped by projection"})
    );
    assert_eq!(body["status_code"], json!(200));
    assert!(body["response_bytes"].as_u64().is_some_and(|b| b > 0));
    let run_id = body["run_id"].as_str().expect("run_id present");

    // Issue #9: raw bodies are opt-in; status code and size are always there.
    let (status, lean) = admin(
        &h,
        Method::POST,
        "/api/api_calls/get-item/test",
        Some(json!({"args": {"id": "1"}, "endpoint": "ep-test-run"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {lean:?}");
    assert!(
        lean["raw"].is_null(),
        "no raw without include_raw: {lean:?}"
    );
    assert_eq!(lean["status_code"], json!(200));
    assert_eq!(lean["projected"], json!({"id": "1", "title": "One"}));

    let (summary, calls) = h
        .stores
        .run()
        .get(&switchyard::store::RunVisibility::All, run_id.parse()?)
        .await?
        .expect("the test run was persisted");
    assert_eq!(summary.summary.tool_name, "get-item");
    assert_eq!(
        summary.summary.channel,
        switchyard::store::RunChannel::Test,
        "a test run is an ordinary run with channel = test"
    );
    assert!(summary.summary.finished_at.is_some());
    assert_eq!(calls.len(), 1);

    // An api_call not exposed by the endpoint is a 404, not a 500.
    let (status, _) = admin(
        &h,
        Method::POST,
        "/api/api_calls/no-such-call/test",
        Some(json!({"args": {}, "endpoint": "ep-test-run"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    h.db.teardown().await
}

#[tokio::test]
async fn script_test_run_reports_the_per_call_breakdown_in_input_order() -> Result<()> {
    let h = setup().await?;
    let fixture = Fixture::start().await;
    fixture.set(
        "/items",
        Behavior::Json(json!({"items": [{"id": "1", "title": "One"}]})),
    );
    fixture.set(
        "/items/1",
        Behavior::Json(json!({"id": "1", "title": "One"})),
    );

    let service_slug = seed_service(&h.stores, h.admin_id, "svc-script-run", &fixture).await?;
    let tag = Tag(slug("tr-script"));
    h.stores
        .api_call()
        .create(
            &get_item_call(h.admin_id, &service_slug),
            &BTreeSet::from([tag.clone()]),
        )
        .await?;
    h.stores
        .api_call()
        .create(
            &list_items_call(h.admin_id, &service_slug),
            &BTreeSet::from([tag.clone()]),
        )
        .await?;
    h.stores
        .script()
        .create(
            &ScriptDef {
                access: switchyard::model::Access::Read,
                output_schema: serde_json::json!({}),
                scope: h.admin_scope(),
                slug: slug("item-summary"),
                source: SUMMARY_SCRIPT_SOURCE.to_owned(),
                params: Vec::new(),
                instances: BTreeSet::from([common::inst(&service_slug)]),
                budgets: Budgets::default(),
                description: None,
                endpoints: Default::default(),
                commands: Default::default(),
                agents: Default::default(),
            },
            &BTreeSet::from([tag.clone()]),
        )
        .await?;
    h.stores
        .endpoint()
        .create(&EndpointDef {
            scope: h.admin_scope(),
            slug: slug("ep-script-run"),
            items: vec![
                EndpointItem::Instance(common::inst(&service_slug)),
                EndpointItem::Script(slug("item-summary")),
            ],
            write_ceiling: Access::Read,
            budgets: Budgets::default(),
            instructions: None,
            enabled: true,
            aliases: BTreeMap::new(),
        })
        .await?;

    let (status, body) = admin(
        &h,
        Method::POST,
        "/api/scripts/item-summary/test",
        // Issue #10: no `args` at all means `{}`.
        Some(json!({"endpoint": "ep-script-run", "include_raw": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body:?}");
    assert!(body["failure"].is_null());
    assert_eq!(body["value"]["count"], json!(1));

    let calls = body["calls"].as_array().expect("calls array");
    assert_eq!(calls.len(), 2, "the script made two upstream calls");
    // Input order — the script calls `list` before `get`.
    assert_eq!(calls[0]["api_call_slug"], json!("list-items"));
    assert_eq!(calls[1]["api_call_slug"], json!("get-item"));
    assert_eq!(calls[0]["status_code"], json!(200));
    assert!(calls[0]["raw"].is_object());

    let (status, lean) = admin(
        &h,
        Method::POST,
        "/api/scripts/item-summary/test",
        Some(json!({"args": null, "endpoint": "ep-script-run"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {lean:?}");
    let calls = lean["calls"].as_array().expect("calls array");
    assert!(calls.iter().all(|c| c["raw"].is_null()), "raw is opt-in");
    assert!(calls.iter().all(|c| c["response_bytes"].is_u64()));

    h.db.teardown().await
}

#[tokio::test]
async fn a_failing_script_test_reports_a_line_number_and_snippet() -> Result<()> {
    let h = setup().await?;
    let fixture = Fixture::start().await;
    let service_slug = seed_service(&h.stores, h.admin_id, "svc-script-fail", &fixture).await?;
    let tag = Tag(slug("tr-fail"));
    h.stores
        .script()
        .create(
            &ScriptDef {
                access: switchyard::model::Access::Read,
                output_schema: serde_json::json!({}),
                scope: h.admin_scope(),
                slug: slug("broken-script"),
                // A syntax error on a real line: no network, and `snippet_with_caret` quotes it.
                source: "let x = 1;\nlet y = ;".to_owned(),
                params: Vec::new(),
                instances: BTreeSet::new(),
                budgets: Budgets::default(),
                description: None,
                endpoints: Default::default(),
                commands: Default::default(),
                agents: Default::default(),
            },
            &BTreeSet::from([tag.clone()]),
        )
        .await?;
    h.stores
        .endpoint()
        .create(&EndpointDef {
            scope: h.admin_scope(),
            slug: slug("ep-script-fail"),
            items: vec![EndpointItem::Script(slug("broken-script"))],
            write_ceiling: Access::Read,
            budgets: Budgets::default(),
            instructions: None,
            enabled: true,
            aliases: BTreeMap::new(),
        })
        .await?;
    let _ = service_slug;

    let (status, body) = admin(
        &h,
        Method::POST,
        "/api/scripts/broken-script/test",
        Some(json!({"args": {}, "endpoint": "ep-script-fail"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a test-run failure is a 200 with `failure` set: {body:?}"
    );
    assert!(body["value"].is_null());
    let failure = &body["failure"];
    assert_eq!(failure["kind"], json!("compile"));
    assert!(failure["line"].as_u64().is_some(), "failure: {failure:?}");
    assert!(
        failure["snippet"].as_str().is_some_and(|s| s.contains('^')),
        "failure: {failure:?}"
    );

    // The run is still persisted — a test run is a real run, success or not.
    let run_id: uuid::Uuid = body["run_id"].as_str().unwrap().parse()?;
    assert!(
        h.stores
            .run()
            .get(&switchyard::store::RunVisibility::All, run_id)
            .await?
            .is_some()
    );

    h.db.teardown().await
}
