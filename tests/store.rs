//! `store` round-trips through the public API against a scratch Postgres (skipped without
//! `TEST_DATABASE_URL`). Instance writes are `pub(crate)` (I5): unit-tested in `src/store`.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use common::ScratchDb;

use switchyard::model::{
    Access, ApiCall, Budgets, EndpointDef, Origin, Pagination, Param, ParamLocation, ParamType,
    Scope, Service, Slug,
};
use switchyard::store::{StoreError, Stores};

fn slug(s: &str) -> Slug {
    s.parse().expect("valid slug")
}

fn sample_service(owner_id: uuid::Uuid, name: &str) -> Service {
    let base_url: url::Url = format!("https://{name}.example.com/").parse().unwrap();
    Service {
        scope: Scope::User(owner_id),
        slug: slug(name),
        base_url: base_url.clone(),
        origin_allowlist: BTreeSet::from([Origin::of(&base_url).unwrap()]),
        default_headers: BTreeMap::from([("Accept".to_string(), "application/json".to_string())]),
        timeout_ms: 5_000,
        max_concurrency: 4,
        rate_limit_per_min: Some(60),
        max_response_bytes: 1_000_000,
    }
}

fn plain_param(name: &str, position: i32) -> Param {
    Param {
        name: name.to_owned(),
        location: ParamLocation::Query,
        ty: ParamType::String,
        required: false,
        default: None,
        fixed: None,
        enum_values: None,
        description: None,
        position,
    }
}

fn sample_api_call(
    owner_id: uuid::Uuid,
    service_slug: &Slug,
    name: &str,
    params: Vec<Param>,
) -> ApiCall {
    ApiCall {
        scope: Scope::User(owner_id),
        slug: slug(name),
        service_slug: service_slug.clone(),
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
        params,
        description: None,
    }
}

#[tokio::test]
async fn service_round_trips() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());

    let owner_id = db.create_user().await?;
    let service = sample_service(owner_id, "acme");
    stores.service().create(&service).await?;
    let fetched = stores
        .service()
        .get_by_slug(Scope::User(owner_id), &service.slug)
        .await?
        .expect("service exists");
    assert_eq!(fetched, service);

    db.teardown().await
}

#[tokio::test]
async fn api_call_params_come_back_in_position_order() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());

    let owner_id = db.create_user().await?;
    let service = sample_service(owner_id, "params-svc");
    stores.service().create(&service).await?;

    // Deliberately out of position order in the input Vec.
    let params = vec![
        plain_param("gamma", 2),
        plain_param("alpha", 0),
        plain_param("beta", 1),
    ];
    let api_call = sample_api_call(owner_id, &service.slug, "list", params);
    stores
        .api_call()
        .create(&api_call, &BTreeSet::new())
        .await?;

    let fetched = stores
        .api_call()
        .get(Scope::User(owner_id), &service.slug, &api_call.slug)
        .await?
        .expect("api_call exists");
    let names: Vec<&str> = fetched
        .api_call
        .params
        .iter()
        .map(|p| p.name.as_str())
        .collect();
    assert_eq!(names, vec!["alpha", "beta", "gamma"]);
    let positions: Vec<i32> = fetched.api_call.params.iter().map(|p| p.position).collect();
    assert_eq!(positions, vec![0, 1, 2]);

    db.teardown().await
}

#[tokio::test]
async fn script_declared_call_allowlist_round_trips() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());

    let owner_id = db.create_user().await?;
    let service = sample_service(owner_id, "script-svc");
    stores.service().create(&service).await?;
    let call_a = sample_api_call(owner_id, &service.slug, "call-a", vec![]);
    let call_b = sample_api_call(owner_id, &service.slug, "call-b", vec![]);
    stores.api_call().create(&call_a, &BTreeSet::new()).await?;
    stores.api_call().create(&call_b, &BTreeSet::new()).await?;

    let inst = common::instance_for(&stores, &service).await?;
    let manifest = BTreeSet::from([inst.clone()]);
    // A script's budget opinion (I6) and param descriptions round-trip.
    let budgets = Budgets {
        max_calls: Some(3),
        max_bytes: Some(50_000),
        wall_clock: Some(std::time::Duration::from_millis(1_500)),
        max_pages: Some(2),
        max_concurrency: Some(1),
    };
    let script = switchyard::model::ScriptDef {
        scope: Scope::User(owner_id),
        slug: slug("aggregate"),
        source: "let r = api(\"script-svc-inst\", \"call-a\", #{}); r".to_owned(),
        params: vec![Param {
            location: ParamLocation::Local,
            description: Some("how many rows to fetch".to_owned()),
            ..plain_param("limit", 0)
        }],
        instances: manifest.clone(),
        budgets,
        description: Some("aggregates two calls".to_owned()),
        endpoints: Default::default(),
        commands: Default::default(),
        agents: Default::default(),
    };
    stores.script().create(&script, &BTreeSet::new()).await?;

    let fetched = stores
        .script()
        .get(Scope::User(owner_id), &script.slug)
        .await?
        .expect("script exists");
    assert_eq!(fetched.script.instances, manifest);
    assert_eq!(fetched.script.params.len(), 1);
    assert_eq!(fetched.script.params[0].location, ParamLocation::Local);
    assert_eq!(
        fetched.script.params[0].description.as_deref(),
        Some("how many rows to fetch")
    );
    assert_eq!(fetched.script.budgets, budgets);

    db.teardown().await
}

#[tokio::test]
async fn malformed_jsonb_is_a_typed_error_not_a_panic() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());

    let owner_id = db.create_user().await?;
    let service = sample_service(owner_id, "malformed-svc");
    stores.service().create(&service).await?;

    // Corrupt `origin_allowlist` directly — a plain JSON string is valid JSONB but not the
    // array of origin strings this store expects.
    use sea_orm::{ConnectionTrait, Statement};
    db.conn
        .execute(Statement::from_sql_and_values(
            db.conn.get_database_backend(),
            "UPDATE services SET origin_allowlist = '\"not-an-array\"'::jsonb WHERE slug = $1",
            [service.slug.as_str().into()],
        ))
        .await?;

    let err = stores
        .service()
        .get_by_slug(Scope::User(owner_id), &service.slug)
        .await
        .expect_err("malformed origin_allowlist must be a typed error");
    assert!(
        matches!(err, StoreError::Malformed(_)),
        "got {err:?} instead"
    );

    db.teardown().await
}

#[tokio::test]
async fn definitions_generation_bumps_on_a_definition_write() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());

    let owner_id = db.create_user().await?;
    let before = stores.meta().definitions_generation().await?;
    stores
        .service()
        .create(&sample_service(owner_id, "gen-svc"))
        .await?;
    let after = stores.meta().definitions_generation().await?;
    assert_eq!(after, before + 1);

    db.teardown().await
}

#[tokio::test]
async fn endpoint_round_trips_items_aliases_and_budgets() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());

    let user = db.create_user().await?;
    let owner_id = Scope::User(user);
    let service = sample_service(user, "ep-svc");
    stores.service().create(&service).await?;
    stores
        .api_call()
        .create(
            &sample_api_call(user, &service.slug, "ep-call", vec![]),
            &BTreeSet::new(),
        )
        .await?;
    let inst = common::instance_for(&stores, &service).await?;
    let endpoint = EndpointDef {
        scope: owner_id,
        slug: slug("demo"),
        items: vec![switchyard::model::EndpointItem::Instance(inst.clone())],
        write_ceiling: Access::Read,
        budgets: Budgets {
            max_calls: Some(10),
            max_bytes: Some(1_000_000),
            wall_clock: Some(std::time::Duration::from_secs(30)),
            max_pages: Some(5),
            max_concurrency: Some(2),
        },
        instructions: Some("demo endpoint".to_owned()),
        enabled: true,
        aliases: BTreeMap::from([(
            "renamed".to_owned(),
            switchyard::model::AliasTarget::Method {
                instance: inst,
                method: slug("ep-call"),
            },
        )]),
    };
    stores.endpoint().create(&endpoint).await?;

    let fetched = stores
        .endpoint()
        .get(owner_id, &endpoint.slug)
        .await?
        .expect("endpoint exists");
    assert_eq!(fetched, endpoint);

    db.teardown().await
}

#[tokio::test]
async fn api_call_param_description_round_trips() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());

    let owner_id = db.create_user().await?;
    let service = sample_service(owner_id, "param-desc-svc");
    stores.service().create(&service).await?;

    let param = Param {
        description: Some("the search query".to_owned()),
        ..plain_param("q", 0)
    };
    let api_call = sample_api_call(owner_id, &service.slug, "search", vec![param]);
    stores
        .api_call()
        .create(&api_call, &BTreeSet::new())
        .await?;

    let fetched = stores
        .api_call()
        .get(Scope::User(owner_id), &service.slug, &api_call.slug)
        .await?
        .expect("api_call exists");
    assert_eq!(
        fetched.api_call.params[0].description.as_deref(),
        Some("the search query")
    );

    db.teardown().await
}
