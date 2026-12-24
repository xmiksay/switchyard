//! `resolve::build_plan` against a real scratch Postgres (skipped without `TEST_DATABASE_URL`).
//! The foreign-origin auth provider case (I5) needs the `pub(crate)` `AuthProviderStore::create`,
//! so it is a unit test in `src/resolve/mod.rs` and `src/resolve/auth_bind.rs` instead.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use anyhow::Result;
use common::ScratchDb;

use switchyard::model::{
    Access, ApiCall, Budgets, EndpointDef, Origin, Pagination, Scope, ScriptDef, Slug, Tag, TagExpr,
};
use switchyard::resolve::{PlanCache, ResolveError, build_plan};
use switchyard::store::Stores;

fn slug(s: &str) -> Slug {
    s.parse().expect("valid slug")
}

fn tag(s: &str) -> Tag {
    Tag(slug(s))
}

fn service(owner_id: uuid::Uuid, name: &str, allow_self: bool) -> switchyard::model::Service {
    let base_url: url::Url = format!("https://{name}.example.com/").parse().unwrap();
    let mut origin_allowlist = BTreeSet::new();
    if allow_self {
        origin_allowlist.insert(Origin::of(&base_url).unwrap());
    }
    switchyard::model::Service {
        scope: Scope::User(owner_id),
        slug: slug(name),
        base_url,
        origin_allowlist,
        default_headers: BTreeMap::new(),
        timeout_ms: 5_000,
        max_concurrency: 4,
        rate_limit_per_min: None,
        max_response_bytes: 1_000_000,
    }
}

fn api_call(owner_id: uuid::Uuid, service_slug: &Slug, name: &str, access: Access) -> ApiCall {
    ApiCall {
        scope: Scope::User(owner_id),
        slug: slug(name),
        service_slug: service_slug.clone(),
        method: http::Method::GET,
        path_template: "/things".to_owned(),
        query_fixed: BTreeMap::new(),
        body_template: None,
        access,
        idempotent: true,
        projection: None,
        pagination: Pagination::None,
        timeout_ms: None,
        max_response_bytes: None,
        params: vec![],
        description: None,
    }
}

fn script(
    owner_id: uuid::Uuid,
    name: &str,
    callable: BTreeMap<String, Slug>,
    budgets: Budgets,
) -> ScriptDef {
    ScriptDef {
        scope: Scope::User(owner_id),
        slug: slug(name),
        source: "()".to_owned(),
        params: vec![],
        callable,
        budgets,
        description: None,
    }
}

fn endpoint(
    owner_id: uuid::Uuid,
    name: &str,
    expr: TagExpr,
    write_ceiling: Access,
    budgets: Budgets,
) -> EndpointDef {
    EndpointDef {
        scope: Scope::User(owner_id),
        slug: slug(name),
        tag_expr: expr,
        write_ceiling,
        budgets,
        instructions: None,
        enabled: true,
        aliases: BTreeMap::new(),
        auth_providers: BTreeSet::new(),
    }
}

#[tokio::test]
async fn resolves_exact_tool_set_and_origin_set() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let owner_id = db.create_user().await?;

    let svc = service(owner_id, "svc-exact", true);
    stores.service().create(&svc).await?;
    let call = api_call(owner_id, &svc.slug, "call-a", Access::Read);
    stores
        .api_call()
        .create(&call, &BTreeSet::from([tag("expose")]))
        .await?;
    let hidden = api_call(owner_id, &svc.slug, "call-hidden", Access::Read);
    stores
        .api_call()
        .create(&hidden, &BTreeSet::from([tag("other")]))
        .await?;
    let callable = BTreeMap::from([("helper".to_owned(), call.slug.clone())]);
    let scr = script(owner_id, "script-a", callable, Budgets::default());
    stores
        .script()
        .create(&scr, &BTreeSet::from([tag("expose")]))
        .await?;

    let ep = endpoint(
        owner_id,
        "ep-exact",
        TagExpr::Has(tag("expose")),
        Access::Read,
        Budgets::default(),
    );
    stores.endpoint().create(&ep).await?;

    let plan = build_plan(&stores, Scope::User(owner_id), &ep.slug).await?;
    let mut names: Vec<&str> = plan.tools.iter().map(|t| t.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, vec!["call-a", "script-a"]);
    assert_eq!(
        plan.origins,
        BTreeSet::from([Origin::of(&svc.base_url).unwrap()])
    );

    db.teardown().await
}

#[tokio::test]
async fn origin_escaping_allowlist_fails_the_whole_plan() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let owner_id = db.create_user().await?;

    let svc = service(owner_id, "svc-escape", false);
    stores.service().create(&svc).await?;
    let call = api_call(owner_id, &svc.slug, "call-a", Access::Read);
    stores
        .api_call()
        .create(&call, &BTreeSet::from([tag("expose")]))
        .await?;
    let ep = endpoint(
        owner_id,
        "ep-escape",
        TagExpr::Has(tag("expose")),
        Access::Read,
        Budgets::default(),
    );
    stores.endpoint().create(&ep).await?;

    let err = build_plan(&stores, Scope::User(owner_id), &ep.slug)
        .await
        .unwrap_err();
    assert!(matches!(err, ResolveError::OriginNotAllowed { .. }));

    db.teardown().await
}

#[tokio::test]
async fn script_cannot_reach_a_declared_but_unselected_api_call() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let owner_id = db.create_user().await?;

    let svc = service(owner_id, "svc-i1", true);
    stores.service().create(&svc).await?;
    let call_a = api_call(owner_id, &svc.slug, "call-a", Access::Read);
    stores
        .api_call()
        .create(&call_a, &BTreeSet::from([tag("expose")]))
        .await?;
    let call_b = api_call(owner_id, &svc.slug, "call-b", Access::Read);
    stores
        .api_call()
        .create(&call_b, &BTreeSet::from([tag("other")]))
        .await?;

    let callable = BTreeMap::from([
        ("a".to_owned(), call_a.slug.clone()),
        ("b".to_owned(), call_b.slug.clone()),
    ]);
    let scr = script(owner_id, "script-i1", callable, Budgets::default());
    stores
        .script()
        .create(&scr, &BTreeSet::from([tag("expose")]))
        .await?;

    let ep = endpoint(
        owner_id,
        "ep-i1",
        TagExpr::Has(tag("expose")),
        Access::Read,
        Budgets::default(),
    );
    stores.endpoint().create(&ep).await?;

    let plan = build_plan(&stores, Scope::User(owner_id), &ep.slug).await?;
    let reachable = plan.callable_by.get(&scr.slug).expect("script planned");
    assert_eq!(reachable.get("a"), Some(&call_a.slug));
    assert_eq!(reachable.get("b"), None);

    db.teardown().await
}

#[tokio::test]
async fn read_ceiling_endpoint_refuses_a_write_api_call() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let owner_id = db.create_user().await?;

    let svc = service(owner_id, "svc-ceiling", true);
    stores.service().create(&svc).await?;
    let call = api_call(owner_id, &svc.slug, "call-w", Access::Write);
    stores
        .api_call()
        .create(&call, &BTreeSet::from([tag("expose")]))
        .await?;
    let ep = endpoint(
        owner_id,
        "ep-ceiling",
        TagExpr::Has(tag("expose")),
        Access::Read,
        Budgets::default(),
    );
    stores.endpoint().create(&ep).await?;

    let err = build_plan(&stores, Scope::User(owner_id), &ep.slug)
        .await
        .unwrap_err();
    assert!(matches!(err, ResolveError::WriteCeilingViolation { .. }));

    db.teardown().await
}

#[tokio::test]
async fn script_budget_narrows_but_never_widens_the_endpoints() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let owner_id = db.create_user().await?;

    let narrow = script(
        owner_id,
        "script-narrow",
        BTreeMap::new(),
        Budgets {
            max_calls: Some(3),
            ..Budgets::default()
        },
    );
    stores
        .script()
        .create(&narrow, &BTreeSet::from([tag("expose")]))
        .await?;
    let wide = script(
        owner_id,
        "script-wide",
        BTreeMap::new(),
        Budgets {
            max_calls: Some(100),
            ..Budgets::default()
        },
    );
    stores
        .script()
        .create(&wide, &BTreeSet::from([tag("expose")]))
        .await?;

    let ep = endpoint(
        owner_id,
        "ep-budget",
        TagExpr::Has(tag("expose")),
        Access::Read,
        Budgets {
            max_calls: Some(10),
            ..Budgets::default()
        },
    );
    stores.endpoint().create(&ep).await?;

    let plan = build_plan(&stores, Scope::User(owner_id), &ep.slug).await?;
    // The script's own opinion (3) is narrower than the endpoint's (10) — it wins.
    assert_eq!(
        plan.tool("script-narrow")
            .expect("tool exists")
            .budgets
            .max_calls,
        Some(3)
    );
    // A wider script opinion (100) never widens the endpoint's ceiling (10).
    assert_eq!(
        plan.tool("script-wide")
            .expect("tool exists")
            .budgets
            .max_calls,
        Some(10)
    );

    db.teardown().await
}

#[tokio::test]
async fn digest_is_stable_and_changes_with_a_definition() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let owner_id = db.create_user().await?;

    let svc = service(owner_id, "svc-digest", true);
    stores.service().create(&svc).await?;
    let call = api_call(owner_id, &svc.slug, "call-a", Access::Read);
    stores
        .api_call()
        .create(&call, &BTreeSet::from([tag("expose")]))
        .await?;
    let ep = endpoint(
        owner_id,
        "ep-digest",
        TagExpr::Has(tag("expose")),
        Access::Read,
        Budgets::default(),
    );
    stores.endpoint().create(&ep).await?;

    let plan1 = build_plan(&stores, Scope::User(owner_id), &ep.slug).await?;
    let plan2 = build_plan(&stores, Scope::User(owner_id), &ep.slug).await?;
    assert_eq!(plan1.digest, plan2.digest);

    let mut changed = call.clone();
    changed.path_template = "/other-things".to_owned();
    stores
        .api_call()
        .update(&changed, &BTreeSet::from([tag("expose")]))
        .await?;

    let plan3 = build_plan(&stores, Scope::User(owner_id), &ep.slug).await?;
    assert_ne!(plan1.digest, plan3.digest);

    db.teardown().await
}

#[tokio::test]
async fn cache_returns_same_arc_until_generation_bumps() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let owner_id = db.create_user().await?;

    let svc = service(owner_id, "svc-cache", true);
    stores.service().create(&svc).await?;
    let call = api_call(owner_id, &svc.slug, "call-a", Access::Read);
    stores
        .api_call()
        .create(&call, &BTreeSet::from([tag("expose")]))
        .await?;
    let ep = endpoint(
        owner_id,
        "ep-cache",
        TagExpr::Has(tag("expose")),
        Access::Read,
        Budgets::default(),
    );
    stores.endpoint().create(&ep).await?;

    let cache = PlanCache::new();
    let first = cache
        .get_or_build(&stores, Scope::User(owner_id), &ep.slug)
        .await?;
    let second = cache
        .get_or_build(&stores, Scope::User(owner_id), &ep.slug)
        .await?;
    assert!(Arc::ptr_eq(&first, &second));

    // Any definition write bumps `meta.definitions_generation` in the same transaction.
    stores
        .service()
        .create(&service(owner_id, "svc-cache-other", true))
        .await?;

    let third = cache
        .get_or_build(&stores, Scope::User(owner_id), &ep.slug)
        .await?;
    assert!(!Arc::ptr_eq(&first, &third));

    db.teardown().await
}
