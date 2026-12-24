//! `src/pack/` against real scratch Postgres instances (skipped without `TEST_DATABASE_URL`).
//! Headline: export from one instance, import into another, and `resolve::build_plan` produces
//! a byte-identical digest — while the auth binding, never carried by a pack, is not reproduced.

mod api_support;
mod common;
mod fixture;

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use axum::http::{Method, StatusCode};
use common::ScratchDb;
use serde_json::json;

use fixture::harness::loopback_pool;
use fixture::{Behavior, Fixture};
use switchyard::http::{SsrfPolicy, UpstreamPool};
use switchyard::model::{
    Access, ApiCall, Budgets, EndpointDef, EndpointItem, Origin, Pagination, Scope, Service, Slug,
    Tag,
};
use switchyard::pack::{self, Pack};
use switchyard::resolve::build_plan;
use switchyard::store::Stores;
use uuid::Uuid;

fn slug(s: &str) -> Slug {
    s.parse().expect("valid slug")
}

fn tag(s: &str) -> Tag {
    Tag(slug(s))
}

fn service(owner_id: Uuid, name: &str) -> Service {
    let base_url: url::Url = format!("https://{name}.example.com/").parse().unwrap();
    Service {
        scope: Scope::User(owner_id),
        slug: slug(name),
        base_url: base_url.clone(),
        origin_allowlist: BTreeSet::from([Origin::of(&base_url).unwrap()]),
        default_headers: BTreeMap::new(),
        timeout_ms: 5_000,
        max_concurrency: 4,
        rate_limit_per_min: None,
        max_response_bytes: 1_000_000,
    }
}

/// Seeds one service, one tagged api_call, and one endpoint selecting it — the smallest
/// definition set that still gives `resolve::build_plan` something to compile.
async fn seed_minimal(stores: &Stores, owner_id: Uuid, suffix: &str) -> Result<Slug> {
    let svc = service(owner_id, &format!("svc-{suffix}"));
    stores.service().create(&svc).await?;
    let call = ApiCall {
        scope: Scope::User(owner_id),
        slug: slug(&format!("call-{suffix}")),
        service_slug: svc.slug.clone(),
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
        params: Vec::new(),
        description: Some("Fetch every thing.".to_owned()),
    };
    stores
        .api_call()
        .create(&call, &BTreeSet::from([tag("expose")]))
        .await?;
    let ep = EndpointDef {
        scope: Scope::User(owner_id),
        slug: slug(&format!("ep-{suffix}")),
        items: vec![EndpointItem::Instance(
            common::instance_for(stores, &svc).await?,
        )],
        write_ceiling: Access::Read,
        budgets: Budgets::default(),
        instructions: None,
        enabled: true,
        aliases: BTreeMap::new(),
    };
    stores.endpoint().create(&ep).await?;
    Ok(ep.slug)
}

/// The highest-value test, restated for 2b: a pack carries no authorization at all, so
/// "export → wipe → import" reproduces everything but the instance's credential binding. The
/// source instance is bound to a `token` authorization (over the session API — binding is I5's
/// human step); the imported one arrives as `none`, and the plan it resolves to is exactly the
/// source plan from before the binding (same digest, same origins).
#[tokio::test]
async fn pack_export_reimport_reproduces_everything_but_the_authorization() -> Result<()> {
    let Some(source) = api_support::setup().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    let source_owner = source.admin_id;
    let ep_slug = seed_minimal(&source.stores, source_owner, "authbind").await?;
    let unbound = build_plan(&source.stores, Scope::User(source_owner), &ep_slug).await?;

    let (status, body) = api_support::admin(
        &source,
        Method::POST,
        "/api/authorizations",
        Some(
            json!({"slug": "tok-authbind", "kind": "token", "credential": "test-roundtrip-token"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {body:?}");
    let (status, body) = api_support::admin(
        &source,
        Method::PUT,
        "/api/instances/svc-authbind-inst",
        Some(json!({"service": "svc-authbind", "authorization": "tok-authbind"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body:?}");
    let bound = build_plan(&source.stores, Scope::User(source_owner), &ep_slug).await?;
    assert_ne!(
        unbound.digest, bound.digest,
        "the binding is part of the plan"
    );

    let exported =
        pack::export_endpoint(&source.stores, Scope::User(source_owner), &ep_slug).await?;
    pack::validate(&exported).expect("exported pack is always valid");
    let yaml = serde_norway::to_string(&exported)?;
    assert!(!yaml.contains("tok-authbind") && !yaml.contains("test-roundtrip-token"));

    let Some(target) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    target.migrate_up().await?;
    let target_stores = Stores::for_tests(target.conn.clone());
    let target_owner = Scope::User(target.create_user().await?);
    pack::import(&target_stores, &exported, false, target_owner).await?;

    let plan_target = build_plan(&target_stores, target_owner, &ep_slug).await?;
    assert_eq!(unbound.digest, plan_target.digest);
    assert_eq!(unbound.origins, plan_target.origins);
    let imported = target_stores
        .instance()
        .get(target_owner, &slug("svc-authbind-inst"))
        .await?
        .expect("instance imported");
    assert_eq!(
        imported.authorization, None,
        "a pack never carries an authorization"
    );

    source.db.teardown().await?;
    target.teardown().await?;
    Ok(())
}

#[tokio::test]
async fn dry_run_writes_nothing() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let owner = db.create_user().await?;
    let ep_slug = seed_minimal(&stores, owner, "dryrun-source").await?;
    let exported = pack::export_endpoint(&stores, Scope::User(owner), &ep_slug).await?;

    let Some(target) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    target.migrate_up().await?;
    let target_stores = Stores::for_tests(target.conn.clone());
    let target_owner = Scope::User(target.create_user().await?);

    let report = pack::import(&target_stores, &exported, true, target_owner).await?;
    assert!(
        !report.is_idempotent_no_op(),
        "a dry run into an empty db reports creates"
    );
    assert!(
        target_stores
            .endpoint()
            .get(target_owner, &ep_slug)
            .await?
            .is_none()
    );
    for slug_str in exported.services.keys() {
        assert!(
            target_stores
                .service()
                .get_by_slug(target_owner, &slug(slug_str))
                .await?
                .is_none()
        );
    }

    db.teardown().await?;
    target.teardown().await?;
    Ok(())
}

#[tokio::test]
async fn import_is_idempotent_in_state_and_digest() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let owner = db.create_user().await?;
    let ep_slug = seed_minimal(&stores, owner, "idem-source").await?;
    let exported = pack::export_endpoint(&stores, Scope::User(owner), &ep_slug).await?;

    let Some(target) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    target.migrate_up().await?;
    let target_stores = Stores::for_tests(target.conn.clone());
    let target_owner = Scope::User(target.create_user().await?);

    let first = pack::import(&target_stores, &exported, false, target_owner).await?;
    assert!(!first.is_idempotent_no_op());
    let digest_after_first = build_plan(&target_stores, target_owner, &ep_slug)
        .await?
        .digest;

    let second = pack::import(&target_stores, &exported, false, target_owner).await?;
    assert!(
        second.is_idempotent_no_op(),
        "re-importing an unchanged pack must be a no-op"
    );
    let digest_after_second = build_plan(&target_stores, target_owner, &ep_slug)
        .await?
        .digest;
    assert_eq!(digest_after_first, digest_after_second);

    db.teardown().await?;
    target.teardown().await?;
    Ok(())
}

#[test]
fn validation_reports_multiple_independent_failures_at_once() {
    let pack = Pack {
        version: 999, // failure #1: unsupported version
        services: BTreeMap::new(),
        api_calls: BTreeMap::new(),
        instances: BTreeMap::new(),
        scripts: BTreeMap::new(),
        endpoints: BTreeMap::from([(
            "ep-bad".to_owned(),
            switchyard::pack::PackEndpoint {
                // failure #2: an item this pack never declares
                items: vec![switchyard::pack::PackEndpointItem::Instance(
                    "ghost".to_owned(),
                )],
                write_ceiling: "read".to_owned(),
                budgets: Default::default(),
                instructions: None,
                enabled: true,
                // failure #3: alias target this pack never declares
                aliases: BTreeMap::from([(
                    "renamed".to_owned(),
                    switchyard::pack::PackAliasTarget::Script("ghost-script".to_owned()),
                )]),
                v1: Default::default(),
            },
        )]),
        tags: BTreeSet::from(["orphaned-tag".to_owned()]), // failure #4: tag vocabulary mismatch
    };
    let errors = pack::validate(&pack).unwrap_err();
    assert!(
        errors.len() >= 3,
        "expected several independent failures, got {errors:?}"
    );
}

/// A pack carries no auth providers to smuggle a credential-shaped value through any more (see
/// `pack`'s own module doc) — the heuristic still has to catch one pasted into a field a pack
/// author fully controls, like a service's own default headers.
#[test]
fn a_credential_shaped_value_is_rejected() {
    let text = std::fs::read_to_string("examples/demo.pack.yaml").expect("demo pack readable");
    let mut demo: Pack = serde_norway::from_str(&text).expect("demo pack parses");
    demo.services
        .get_mut("demo-api")
        .unwrap()
        .default_headers
        .insert(
            "X-Leaky".to_owned(),
            // A live-looking token where an ordinary header value belongs.
            "ghp_aBcDeFgHiJkLmNoPqRsT1234567890".to_owned(),
        );
    let errors = pack::validate(&demo).unwrap_err();
    assert!(
        errors
            .iter()
            .any(|e| matches!(e, pack::ValidationError::Credential { .. }))
    );
}

/// The demo pack (`examples/demo.pack.yaml`, what `make seed` imports) actually runs: load it,
/// point its one service at a freshly started `tests/fixture::Fixture` — the local fixture
/// server used throughout this test suite, not a real external service — import, resolve, and
/// drive both api_calls for real over `http::bind`/`http::send`/`project::apply`.
#[tokio::test]
async fn demo_pack_resolves_and_runs_against_the_fixture() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let owner = Scope::User(db.create_user().await?);

    let f = Fixture::start().await;
    f.set(
        "/items/1",
        Behavior::Json(serde_json::json!({"id": "1", "title": "One"})),
    );
    f.set(
        "/items",
        Behavior::Json(serde_json::json!({"items": [{"id": "1", "title": "One"}]})),
    );

    let text = std::fs::read_to_string("examples/demo.pack.yaml")?;
    let mut demo: Pack = serde_norway::from_str(&text)?;
    let svc = demo
        .services
        .get_mut("demo-api")
        .expect("demo-api in the pack");
    svc.base_url = f.base_url().to_string();
    svc.origin_allowlist = BTreeSet::from([f.base_url().to_string()]);
    pack::validate(&demo).expect("patched demo pack is still valid");

    pack::import(&stores, &demo, false, owner).await?;
    let plan = build_plan(&stores, owner, &slug("demo")).await?;

    let policy = SsrfPolicy {
        allow_loopback: true,
    };
    let pool: UpstreamPool = loopback_pool();

    // `list-items`, no projection: read the raw upstream JSON straight through.
    let (_, list) = plan
        .method(&slug("demo"), &slug("list-items"))
        .expect("list-items planned");
    let args = switchyard::schema::bind_args(&list.api_call.params, &serde_json::json!({}))?;
    let bound = switchyard::http::bind(&list.api_call, &list.service, &args)?;
    let client = pool.client_for(&list.service).await?;
    let send_params = switchyard::http::SendParams {
        allowlist: &list.service.origin_allowlist,
        policy: &policy,
        auth: None,
        max_response_bytes: list.service.max_response_bytes,
        deadline: std::time::Duration::from_secs(5),
        max_redirects: 5,
    };
    let response = switchyard::http::send(&client, bound, send_params).await?;
    let body: serde_json::Value = serde_json::from_slice(&response.body)?;
    let first_id = body["items"][0]["id"]
        .as_str()
        .expect("first item id")
        .to_owned();

    // `get-item`, with a path param and a definer-fixed query param, projected on the way out.
    let (_, get) = plan
        .method(&slug("demo"), &slug("get-item"))
        .expect("get-item planned");
    let args =
        switchyard::schema::bind_args(&get.api_call.params, &serde_json::json!({"id": first_id}))?;
    let bound = switchyard::http::bind(&get.api_call, &get.service, &args)?;
    let client = pool.client_for(&get.service).await?;
    let send_params = switchyard::http::SendParams {
        allowlist: &get.service.origin_allowlist,
        policy: &policy,
        auth: None,
        max_response_bytes: get.service.max_response_bytes,
        deadline: std::time::Duration::from_secs(5),
        max_redirects: 5,
    };
    let response = switchyard::http::send(&client, bound, send_params).await?;
    let body: serde_json::Value = serde_json::from_slice(&response.body)?;
    let compiled = switchyard::project::CompiledProjection::compile(
        get.api_call
            .projection
            .as_ref()
            .expect("get-item has a projection"),
    )?;
    let projected = switchyard::project::apply(&compiled, &body)?;
    assert_eq!(projected["id"], serde_json::json!("1"));
    assert_eq!(projected["title"], serde_json::json!("One"));

    // The script tool is present and its manifest names the demo instance (I1) — executing it
    // needs the script engine.
    assert!(plan.tool("item-summary").is_some());
    assert_eq!(
        plan.script_instances.get(&slug("item-summary")),
        Some(&BTreeSet::from([slug("demo")]))
    );

    // Every request went to the fixture, over loopback, with no credential in sight.
    assert_eq!(f.seen().len(), 2);

    db.teardown().await?;
    Ok(())
}
