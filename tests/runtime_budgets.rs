//! One test per `Budgets` axis (calls, bytes, wall clock, pages), against the hermetic fixture
//! upstream — plus a full `Executor::run` round trip through a scratch Postgres, proving a
//! run actually gets recorded with a complete snapshot, a digest, and no credential anywhere
//! (a sealed `token` authorization's value really goes upstream, and never into the audit rows).
//!
//! No test here builds an `EndpointPlan` through `resolve::build_plan` — that would need rows in
//! a database this crate doesn't own the schema/store layer for touching directly in a way that's
//! worth the setup cost here. `resolve::plan::EndpointPlan`'s fields are all `pub`, so every test
//! just constructs one by hand, pointed at the fixture.

mod common;
mod fixture;

use std::collections::BTreeMap;
use std::time::Duration;

use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use switchyard::entity::{run_calls, runs};
use switchyard::http::{SsrfPolicy, UrlTemplate};
use switchyard::model::{Access, ApiCall, Budgets, Origin, Pagination, Scope, Slug};
use switchyard::resolve::EndpointPlan;
use switchyard::resolve::plan::{PlannedApiCall, PlannedAuth, PlannedInstance};
use switchyard::runtime::Executor;
use switchyard::runtime::budget::{BudgetAxis, BudgetMeter};
use switchyard::runtime::credentials::RunCredentials;
use switchyard::runtime::dispatch::{CallName, DispatchContext};
use switchyard::runtime::fanout::ConcurrencyLimits;
use switchyard::runtime::partial::{BatchStatus, run_batch};
use switchyard::store::{RunCallerKind, Stores};

use common::ScratchDb;
use fixture::harness::{loopback_pool, service_for, slug};
use fixture::{Behavior, Fixture};

/// One api_call per fixture path, all on the same service, no auth, no projection — everything a
/// budget test needs and nothing more.
fn plan_with_calls(fixture: &Fixture, names: &[&str]) -> EndpointPlan {
    plan_with_calls_paginated(fixture, names, Pagination::None)
}

fn plan_with_calls_paginated(
    fixture: &Fixture,
    names: &[&str],
    pagination: Pagination,
) -> EndpointPlan {
    let service = service_for(fixture);
    let mut calls = Vec::new();
    for name in names {
        let call = ApiCall {
            scope: Scope::Space,
            slug: slug(name),
            service_slug: service.slug.clone(),
            method: ::http::Method::GET,
            path_template: format!("/{name}"),
            query_fixed: BTreeMap::new(),
            body_template: None,
            access: Access::Read,
            idempotent: true,
            projection: None,
            pagination: pagination.clone(),
            timeout_ms: None,
            max_response_bytes: None,
            params: vec![],
            description: None,
        };
        let planned = PlannedApiCall {
            url_template: UrlTemplate::parse(&call.path_template).expect("valid template"),
            origin: Origin::of(&service.base_url).expect("valid origin"),
            api_call: call.clone(),
            service: service.clone(),
            projection: None,
        };
        calls.push(planned);
    }
    EndpointPlan::for_tests(
        "ep-budgets",
        vec![PlannedInstance::for_tests("budget-inst", calls)],
        vec![],
    )
}

async fn run(
    plan: &EndpointPlan,
    fixture: &Fixture,
    budgets: Budgets,
    caller_script: Option<&Slug>,
    items: Vec<(&str, serde_json::Value)>,
) -> (BatchStatus, BudgetMeter) {
    let items = items
        .into_iter()
        .map(|(name, args)| (CallName::Tool(name.to_owned()), args))
        .collect();
    let _ = fixture; // kept for symmetry/readability at call sites
    let pool = loopback_pool();
    let policy = SsrfPolicy {
        allow_loopback: true,
    };
    let credentials = RunCredentials::unauthenticated();
    let ctx = DispatchContext {
        pool: &pool,
        policy: &policy,
        credentials: &credentials,
        max_redirects: 5,
    };
    let limits = ConcurrencyLimits::build(plan, budgets.max_concurrency);
    let meter = BudgetMeter::new(budgets);

    let outcome = run_batch(plan, &ctx, &limits, &meter, caller_script, items).await;
    (outcome.status, meter)
}

fn args() -> serde_json::Value {
    serde_json::json!({})
}

#[tokio::test]
async fn calls_axis_refuses_the_whole_batch_and_attempts_nothing() {
    let f = Fixture::start().await;
    f.set("/call-a", Behavior::Json(serde_json::json!({"ok": true})));
    let plan = plan_with_calls(&f, &["call-a"]);

    let budgets = Budgets {
        max_calls: Some(1),
        ..Budgets::default()
    };
    let items = vec![("call-a", args()), ("call-a", args())];
    let (status, meter) = run(&plan, &f, budgets, None, items).await;

    assert_eq!(status, BatchStatus::AllFailedOnBudget(BudgetAxis::Calls));
    assert_eq!(
        meter.calls_made(),
        0,
        "a refused reservation commits nothing"
    );
    // Nothing was attempted, so the fixture must never have seen a request at all.
    assert!(f.seen().is_empty());
}

#[tokio::test]
async fn bytes_axis_trips_at_the_correct_input_index_under_reversed_completion_order() {
    let f = Fixture::start().await;
    let body = serde_json::json!({"data": "a".repeat(200)});
    let one_item_len = serde_json::to_vec(&body).expect("serializable").len() as u64;

    // Item 0 answers slowly, item 1 answers immediately — completion order is the *reverse* of
    // input order, and the trip must still land on input index 1 regardless.
    f.set(
        "/call-0",
        Behavior::SlowlorisTrickle {
            chunk_bytes: serde_json::to_vec(&body).unwrap(),
            delay: Duration::from_millis(80),
            chunks: 1,
        },
    );
    f.set("/call-1", Behavior::Json(body.clone()));

    let plan = plan_with_calls(&f, &["call-0", "call-1"]);
    let budgets = Budgets {
        max_bytes: Some(one_item_len + one_item_len / 2),
        ..Budgets::default()
    };
    let items = vec![("call-0", args()), ("call-1", args())];
    let (status, meter) = run(&plan, &f, budgets, None, items).await;

    assert_eq!(status, BatchStatus::Partial);
    assert_eq!(
        meter.bytes_in(),
        one_item_len,
        "only the first input index's bytes were committed, regardless of who finished first"
    );
}

#[tokio::test]
async fn wall_clock_axis_is_a_terminal_trip_not_a_per_item_error() {
    let f = Fixture::start().await;
    f.set("/call-a", Behavior::Hang);
    let plan = plan_with_calls(&f, &["call-a"]);

    let budgets = Budgets {
        wall_clock: Some(Duration::from_millis(80)),
        ..Budgets::default()
    };
    let items = vec![("call-a", args())];
    let (status, _meter) = run(&plan, &f, budgets, None, items).await;

    assert_eq!(
        status,
        BatchStatus::AllFailedOnBudget(BudgetAxis::WallClock)
    );
}

#[tokio::test]
async fn pages_axis_trips_once_the_run_wide_page_cap_is_reached() {
    let f = Fixture::start().await;
    // Never terminates on its own — always reports another page.
    f.set(
        "/call-a",
        Behavior::Json(serde_json::json!({"next": "again"})),
    );
    let pagination = Pagination::Cursor {
        next_cursor_path: jsonptr::PointerBuf::from_tokens(["next"]),
        query_param: "cursor".to_owned(),
    };
    let plan = plan_with_calls_paginated(&f, &["call-a"], pagination);

    let budgets = Budgets {
        max_pages: Some(2),
        ..Budgets::default()
    };
    let items = vec![("call-a", args())];
    let (status, meter) = run(&plan, &f, budgets, None, items).await;

    assert_eq!(status, BatchStatus::AllFailedOnBudget(BudgetAxis::Pages));
    assert_eq!(
        f.seen().len(),
        2,
        "exactly the page cap's worth of requests were attempted"
    );
    // The run-level trip means the pages that *were* fetched never get charged to the meter —
    // there is no successful item whose page count could be committed.
    assert_eq!(meter.pages_fetched(), 0);
}

/// A personal `token` authorization holding `sh-super-secret-token`, bound the only way a
/// credential can be (a signed-in session, I5), planned as a [`PlannedAuth::Token`].
async fn sealed_token_authorization(db: &ScratchDb, owner_id: uuid::Uuid) -> PlannedAuth {
    use tower::ServiceExt;
    let router =
        switchyard::server::build_router(db.app_state(switchyard::config::Config::for_tests()));
    let cookie = db.session_cookie(owner_id).await.expect("session");
    let body = serde_json::json!({"slug": "budget-tok", "kind": "token", "credential": "sh-super-secret-token"});
    let request = ::http::Request::builder()
        .method(::http::Method::POST)
        .uri("/api/authorizations")
        .header(::http::header::COOKIE, cookie)
        .header(::http::header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(body.to_string()))
        .expect("request");
    let response = router.oneshot(request).await.expect("router");
    assert_eq!(response.status(), ::http::StatusCode::CREATED);
    let row = sea_orm::ConnectionTrait::query_one(
        &db.conn,
        sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Postgres,
            "SELECT id FROM authorizations WHERE slug = 'budget-tok'".to_owned(),
        ),
    )
    .await
    .expect("db read")
    .expect("authorization row");
    PlannedAuth::Token {
        authorization: slug("budget-tok"),
        id: row.try_get("", "id").expect("id"),
    }
}

/// Not an axis test: proves the whole `Executor::run` path — auth loading, dispatch,
/// recording — writes exactly one `runs` row and one `run_calls` row, with a complete snapshot,
/// the plan's digest, and no credential anywhere in what got persisted.
#[tokio::test]
async fn run_tool_persists_a_complete_run_with_no_credential_leaked() {
    let Some(db) = ScratchDb::create().await.expect("scratch db") else {
        eprintln!("skipping: TEST_DATABASE_URL not set");
        return;
    };
    db.migrate_up().await.expect("migrate");

    let owner_id = db.create_user().await.expect("create user");
    let token = sealed_token_authorization(&db, owner_id).await;

    let f = Fixture::start().await;
    f.set("/call-a", Behavior::Json(serde_json::json!({"value": 42})));
    let mut plan = plan_with_calls(&f, &["call-a"]);
    plan.digest = "digest-for-persistence-test".to_owned();
    // A personal plan, as `resolve::build_plan` would have scoped it from a real endpoint row.
    plan.scope = Scope::User(owner_id);
    for instance in plan.instances.values_mut() {
        instance.auth = token.clone();
    }

    let pool = std::sync::Arc::new(switchyard::http::UpstreamPool::new(
        std::sync::Arc::new(switchyard::http::StaticDns::new()),
        SsrfPolicy {
            allow_loopback: true,
        },
    ));
    let executor = Executor::new(
        Stores::for_tests(db.conn.clone()),
        pool,
        SsrfPolicy {
            allow_loopback: true,
        },
    );

    let result = executor
        .run(switchyard::runtime::RunSpec {
            plan: std::sync::Arc::new(plan),
            tool: "call-a".to_owned(),
            args: args(),
            who: switchyard::authz::Principal::cli(),
            caller: switchyard::store::RunCaller {
                kind: RunCallerKind::ServiceToken,
                id: "test-caller".to_owned(),
                user_id: Some(owner_id),
                token_id: None,
            },
            delegation: switchyard::credential::Delegation::None,
            channel: switchyard::store::RunChannel::Mcp,
            parent: None,
            trigger: None,
        })
        .await
        .expect("the run starts");

    assert!(result.succeeded());
    assert_eq!(result.value, Some(serde_json::json!({"value": 42})));
    // The credential really went out — otherwise the "not persisted" check below is vacuous.
    let sent = f
        .seen()
        .last()
        .and_then(|r| r.headers.get("authorization").cloned());
    assert_eq!(sent.as_deref(), Some("Bearer sh-super-secret-token"));

    let stores = Stores::for_tests(db.conn.clone());
    let (summary, calls) = stores
        .run()
        .get(&switchyard::store::RunVisibility::All, result.run_id)
        .await
        .expect("db read")
        .expect("run row exists");
    assert_eq!(summary.summary.calls_made, 1);
    assert_eq!(calls.len(), 1, "one run_calls row per upstream request");
    assert_eq!(calls[0].seq, 0, "seq is the input index");

    // The store facade's own `get()` doesn't surface every column (e.g. `definition_snapshot`,
    // `headers_redacted`) — read the raw rows via the entities directly to check the columns
    // that actually carry the audit story and any residual credential risk.
    let run_row = runs::Entity::find_by_id(result.run_id)
        .one(&db.conn)
        .await
        .expect("db read")
        .expect("run row exists");
    assert_eq!(run_row.definition_digest, "digest-for-persistence-test");
    // The complete compiled slice: api_call, its params, its service, and the folded budgets.
    assert_eq!(
        run_row.definition_snapshot["kind"],
        serde_json::json!("api_call")
    );
    assert!(run_row.definition_snapshot["api_call"]["slug"].is_string());
    assert!(run_row.definition_snapshot["service"]["slug"].is_string());
    assert!(run_row.definition_snapshot["budgets"].is_object());

    let call_rows = run_calls::Entity::find()
        .filter(run_calls::Column::RunId.eq(result.run_id))
        .all(&db.conn)
        .await
        .expect("db read");
    assert_eq!(call_rows.len(), 1);

    // Dump every text-bearing column reachable from these two rows and assert the credential
    // literal is nowhere in it — the structural half (I4) is `Secret`'s job; this is the
    // redaction half's own proof, against what actually got persisted.
    let raw = format!("{run_row:?} {call_rows:?}");
    assert!(!raw.contains("sh-super-secret-token"));

    db.teardown().await.expect("teardown");
}
