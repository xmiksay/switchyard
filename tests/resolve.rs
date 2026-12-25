//! `resolve::build_plan` against a real scratch Postgres (skipped without `TEST_DATABASE_URL`):
//! explicit endpoint items, whole instances as tools, method-name collisions and aliases, the
//! write ceiling as a filter (T6), budgets, the digest and the plan cache. The scope rules and
//! I5 under forged rows are in `tests/resolve_scope.rs`.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use anyhow::Result;
use common::ScratchDb;

use switchyard::model::{
    Access, AliasTarget, ApiCall, Budgets, EndpointDef, EndpointItem, Origin, Pagination, Scope,
    ScriptDef, Service, Slug,
};
use switchyard::resolve::{PlanCache, ResolveError, build_plan};
use switchyard::store::Stores;

fn slug(s: &str) -> Slug {
    s.parse().expect("valid slug")
}

fn service(owner_id: uuid::Uuid, name: &str, allow_self: bool) -> Service {
    let base_url: url::Url = format!("https://{name}.example.com/").parse().unwrap();
    let mut origin_allowlist = BTreeSet::new();
    if allow_self {
        origin_allowlist.insert(Origin::of(&base_url).unwrap());
    }
    Service {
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

/// A service with these api_calls and an authorization-less instance over it.
async fn instance(
    stores: &Stores,
    owner_id: uuid::Uuid,
    name: &str,
    calls: &[(&str, Access)],
) -> Result<Slug> {
    let svc = service(owner_id, name, true);
    stores.service().create(&svc).await?;
    for (call, access) in calls {
        stores
            .api_call()
            .create(
                &api_call(owner_id, &svc.slug, call, *access),
                &BTreeSet::new(),
            )
            .await?;
    }
    common::instance_for(stores, &svc).await
}

fn script(owner_id: uuid::Uuid, name: &str, instances: &[&Slug], budgets: Budgets) -> ScriptDef {
    ScriptDef {
        scope: Scope::User(owner_id),
        slug: slug(name),
        source: "()".to_owned(),
        params: vec![],
        instances: instances.iter().map(|s| (*s).clone()).collect(),
        budgets,
        description: None,
        endpoints: Default::default(),
        commands: Default::default(),
        agents: Default::default(),
    }
}

fn endpoint(
    owner_id: uuid::Uuid,
    name: &str,
    items: Vec<EndpointItem>,
    ceiling: Access,
) -> EndpointDef {
    EndpointDef {
        scope: Scope::User(owner_id),
        slug: slug(name),
        items,
        write_ceiling: ceiling,
        budgets: Budgets::default(),
        instructions: None,
        enabled: true,
        aliases: BTreeMap::new(),
    }
}

async fn db() -> Result<Option<(ScratchDb, Stores, uuid::Uuid)>> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(None);
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let owner_id = db.create_user().await?;
    Ok(Some((db, stores, owner_id)))
}

#[tokio::test]
async fn a_listed_instance_exposes_every_method_and_a_script_its_manifest() -> Result<()> {
    let Some((db, stores, owner)) = db().await? else {
        return Ok(());
    };
    let crm = instance(
        &stores,
        owner,
        "svc-crm",
        &[("list-a", Access::Read), ("get-a", Access::Read)],
    )
    .await?;
    // Only reachable through the script's manifest — never a tool of its own (definer rights).
    let hidden = instance(
        &stores,
        owner,
        "svc-hidden",
        &[("call-hidden", Access::Read)],
    )
    .await?;
    stores
        .script()
        .create(
            &script(owner, "script-a", &[&hidden], Budgets::default()),
            &BTreeSet::new(),
        )
        .await?;
    let ep = endpoint(
        owner,
        "ep-exact",
        vec![
            EndpointItem::Instance(crm.clone()),
            EndpointItem::Script(slug("script-a")),
        ],
        Access::Read,
    );
    stores.endpoint().create(&ep).await?;

    let plan = build_plan(&stores, Scope::User(owner), &ep.slug).await?;
    let names: Vec<&str> = plan.tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, vec!["get-a", "list-a", "script-a"]);
    assert!(
        plan.instances.contains_key(&hidden),
        "the manifest instance is planned"
    );
    assert_eq!(
        plan.script_instances[&slug("script-a")],
        BTreeSet::from([hidden.clone()])
    );
    assert_eq!(plan.origins.len(), 2);

    db.teardown().await
}

#[tokio::test]
async fn two_instances_with_one_method_name_collide_unless_aliased() -> Result<()> {
    let Some((db, stores, owner)) = db().await? else {
        return Ok(());
    };
    let a = instance(&stores, owner, "svc-dup", &[("list-dup", Access::Read)]).await?;
    let svc_b = service(owner, "svc-dup-b", true);
    stores.service().create(&svc_b).await?;
    // A second instance over the *same* service offers the same method name.
    let b = slug("svc-dup-other");
    stores
        .instance()
        .create_without_authorization(&switchyard::model::Instance {
            scope: Scope::User(owner),
            slug: b.clone(),
            service_slug: Some(slug("svc-dup")),
            authorization: None,
            scopes: vec![],
            audience: None,
            bound_origin: "https://svc-dup.example.com".parse()?,
        })
        .await?;
    let mut ep = endpoint(
        owner,
        "ep-dup",
        vec![
            EndpointItem::Instance(a.clone()),
            EndpointItem::Instance(b.clone()),
        ],
        Access::Read,
    );
    stores.endpoint().create(&ep).await?;
    let err = build_plan(&stores, Scope::User(owner), &ep.slug)
        .await
        .unwrap_err();
    assert!(
        matches!(err, ResolveError::DuplicateToolName { .. }),
        "{err:?}"
    );

    ep.aliases = BTreeMap::from([(
        "list-dup-other".to_owned(),
        AliasTarget::Method {
            instance: b.clone(),
            method: slug("list-dup"),
        },
    )]);
    stores.endpoint().update(&ep).await?;
    let plan = build_plan(&stores, Scope::User(owner), &ep.slug).await?;
    let names: Vec<&str> = plan.tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, vec!["list-dup", "list-dup-other"]);

    db.teardown().await
}

#[tokio::test]
async fn a_read_ceiling_filters_write_methods_out_of_tools_and_manifests() -> Result<()> {
    let Some((db, stores, owner)) = db().await? else {
        return Ok(());
    };
    let inst = instance(
        &stores,
        owner,
        "svc-ceiling",
        &[("read-x", Access::Read), ("write-x", Access::Write)],
    )
    .await?;
    stores
        .script()
        .create(
            &script(owner, "script-ceiling", &[&inst], Budgets::default()),
            &BTreeSet::new(),
        )
        .await?;
    let ep = endpoint(
        owner,
        "ep-ceiling",
        vec![
            EndpointItem::Instance(inst.clone()),
            EndpointItem::Script(slug("script-ceiling")),
        ],
        Access::Read,
    );
    stores.endpoint().create(&ep).await?;

    let plan = build_plan(&stores, Scope::User(owner), &ep.slug).await?;
    assert!(plan.tool("read-x").is_some());
    assert!(
        plan.tool("write-x").is_none(),
        "a write method is not a tool here"
    );
    // Nor can the script reach it: the instance's planned methods are the only way in.
    assert!(plan.method(&inst, &slug("write-x")).is_none());
    assert!(plan.method(&inst, &slug("read-x")).is_some());
    db.teardown().await
}

#[tokio::test]
async fn script_budget_narrows_but_never_widens_the_endpoints() -> Result<()> {
    let Some((db, stores, owner)) = db().await? else {
        return Ok(());
    };
    let narrow = Budgets {
        max_calls: Some(3),
        ..Budgets::default()
    };
    let wide = Budgets {
        max_calls: Some(100),
        ..Budgets::default()
    };
    for (name, b) in [("script-narrow", narrow), ("script-wide", wide)] {
        stores
            .script()
            .create(&script(owner, name, &[], b), &BTreeSet::new())
            .await?;
    }
    let mut ep = endpoint(
        owner,
        "ep-budget",
        vec![
            EndpointItem::Script(slug("script-narrow")),
            EndpointItem::Script(slug("script-wide")),
        ],
        Access::Read,
    );
    ep.budgets = Budgets {
        max_calls: Some(10),
        ..Budgets::default()
    };
    stores.endpoint().create(&ep).await?;

    let plan = build_plan(&stores, Scope::User(owner), &ep.slug).await?;
    assert_eq!(
        plan.tool("script-narrow").unwrap().budgets.max_calls,
        Some(3)
    );
    assert_eq!(
        plan.tool("script-wide").unwrap().budgets.max_calls,
        Some(10)
    );
    db.teardown().await
}

#[tokio::test]
async fn digest_is_stable_and_changes_with_a_definition() -> Result<()> {
    let Some((db, stores, owner)) = db().await? else {
        return Ok(());
    };
    let inst = instance(&stores, owner, "svc-digest", &[("call-d", Access::Read)]).await?;
    let ep = endpoint(
        owner,
        "ep-digest",
        vec![EndpointItem::Instance(inst)],
        Access::Read,
    );
    stores.endpoint().create(&ep).await?;

    let plan1 = build_plan(&stores, Scope::User(owner), &ep.slug).await?;
    let plan2 = build_plan(&stores, Scope::User(owner), &ep.slug).await?;
    assert_eq!(plan1.digest, plan2.digest);

    let mut changed = api_call(owner, &slug("svc-digest"), "call-d", Access::Read);
    changed.path_template = "/other-things".to_owned();
    stores.api_call().update(&changed, &BTreeSet::new()).await?;
    let plan3 = build_plan(&stores, Scope::User(owner), &ep.slug).await?;
    assert_ne!(plan1.digest, plan3.digest);
    db.teardown().await
}

#[tokio::test]
async fn cache_returns_same_arc_until_generation_bumps() -> Result<()> {
    let Some((db, stores, owner)) = db().await? else {
        return Ok(());
    };
    let inst = instance(&stores, owner, "svc-cache", &[("call-c", Access::Read)]).await?;
    let ep = endpoint(
        owner,
        "ep-cache",
        vec![EndpointItem::Instance(inst)],
        Access::Read,
    );
    stores.endpoint().create(&ep).await?;

    let cache = PlanCache::new();
    let first = cache
        .get_or_build(&stores, Scope::User(owner), &ep.slug)
        .await?;
    let second = cache
        .get_or_build(&stores, Scope::User(owner), &ep.slug)
        .await?;
    assert!(Arc::ptr_eq(&first, &second));

    // Any definition write bumps `meta.definitions_generation` in the same transaction.
    stores
        .service()
        .create(&service(owner, "svc-cache-other", true))
        .await?;
    let third = cache
        .get_or_build(&stores, Scope::User(owner), &ep.slug)
        .await?;
    assert!(!Arc::ptr_eq(&first, &third));
    db.teardown().await
}
