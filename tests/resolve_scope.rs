//! `resolve::build_plan`'s own enforcement of I5 and the scope rules — over rows written around
//! the store (raw SQL), which is exactly what the defence in depth exists for: "the space never
//! calls anything personal" and "a personal instance uses only its owner's authorization" hold
//! even when the store's write-time checks were bypassed; so does "an authorization uses an
//! external app of its own scope".

mod common;

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use common::ScratchDb;
use sea_orm::{ConnectionTrait, Statement};

use switchyard::model::{
    Access, ApiCall, Budgets, EndpointDef, EndpointItem, Instance, Origin, Pagination, Scope,
    Service, Slug,
};
use switchyard::resolve::{ResolveError, build_plan};
use switchyard::store::Stores;

fn slug(s: &str) -> Slug {
    s.parse().expect("valid slug")
}

fn service(scope: Scope, name: &str, allow_self: bool) -> Service {
    let base_url: url::Url = format!("https://{name}.example.com/").parse().unwrap();
    let origin_allowlist = if allow_self {
        BTreeSet::from([Origin::of(&base_url).unwrap()])
    } else {
        BTreeSet::new()
    };
    Service {
        scope,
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

fn call(scope: Scope, service: &Slug, name: &str) -> ApiCall {
    ApiCall {
        scope,
        slug: slug(name),
        service_slug: service.clone(),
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

fn endpoint(scope: Scope, name: &str, items: Vec<EndpointItem>) -> EndpointDef {
    EndpointDef {
        scope,
        slug: slug(name),
        items,
        write_ceiling: Access::Read,
        budgets: Budgets::default(),
        instructions: None,
        enabled: true,
        aliases: BTreeMap::new(),
    }
}

async fn seeded(stores: &Stores, scope: Scope, name: &str, allow_self: bool) -> Result<Slug> {
    let svc = service(scope, name, allow_self);
    stores.service().create(&svc).await?;
    stores
        .api_call()
        .create(
            &call(scope, &svc.slug, &format!("{name}-call")),
            &BTreeSet::new(),
        )
        .await?;
    common::instance_for(stores, &svc).await
}

/// The space changes only through an approved draft (roadmap 2c).
async fn seeded_space(stores: &Stores, user: uuid::Uuid, name: &str) -> Result<Slug> {
    let svc = service(Scope::Space, name, true);
    let inst = common::versions::instance_over(&svc)?;
    common::versions::put(
        stores,
        user,
        vec![
            common::versions::service(
                &svc,
                &[(
                    call(Scope::Space, &svc.slug, &format!("{name}-call")),
                    BTreeSet::new(),
                )],
            ),
            common::versions::instance(&inst),
        ],
    )
    .await?;
    Ok(inst.slug)
}

async fn sql(db: &ScratchDb, statement: &str) -> Result<()> {
    db.conn
        .execute(Statement::from_string(
            db.conn.get_database_backend(),
            statement.to_owned(),
        ))
        .await?;
    Ok(())
}

async fn setup() -> Result<Option<(ScratchDb, Stores, uuid::Uuid)>> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(None);
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let owner = db.create_user().await?;
    Ok(Some((db, stores, owner)))
}

#[tokio::test]
async fn origin_escaping_allowlist_fails_the_whole_plan() -> Result<()> {
    let Some((db, stores, owner)) = setup().await? else {
        return Ok(());
    };
    let inst = seeded(&stores, Scope::User(owner), "svc-escape", false).await?;
    let ep = endpoint(
        Scope::User(owner),
        "ep-escape",
        vec![EndpointItem::Instance(inst)],
    );
    stores.endpoint().create(&ep).await?;
    let err = build_plan(&stores, Scope::User(owner), &ep.slug)
        .await
        .unwrap_err();
    assert!(matches!(err, ResolveError::OriginNotAllowed { .. }));
    db.teardown().await
}

#[tokio::test]
async fn an_instance_bound_to_another_origin_fails_the_plan() -> Result<()> {
    let Some((db, stores, owner)) = setup().await? else {
        return Ok(());
    };
    let scope = Scope::User(owner);
    let svc = service(scope, "svc-i5", true);
    stores.service().create(&svc).await?;
    stores
        .api_call()
        .create(&call(scope, &svc.slug, "call-i5"), &BTreeSet::new())
        .await?;
    stores
        .instance()
        .create_without_authorization(&Instance {
            scope,
            slug: slug("inst-i5"),
            service_slug: Some(svc.slug.clone()),
            authorization: None,
            scopes: vec![],
            audience: None,
            bound_origin: "https://elsewhere.example.com".parse()?,
        })
        .await?;
    let ep = endpoint(
        scope,
        "ep-i5",
        vec![EndpointItem::Instance(slug("inst-i5"))],
    );
    stores.endpoint().create(&ep).await?;
    let err = build_plan(&stores, scope, &ep.slug).await.unwrap_err();
    assert!(
        matches!(err, ResolveError::InstanceOriginMismatch { .. }),
        "{err:?}"
    );
    db.teardown().await
}

#[tokio::test]
async fn a_personal_instance_over_a_space_service_resolves() -> Result<()> {
    let Some((db, stores, owner)) = setup().await? else {
        return Ok(());
    };
    let svc = service(Scope::Space, "svc-shared", true);
    common::versions::put(
        &stores,
        owner,
        vec![common::versions::service(
            &svc,
            &[(
                call(Scope::Space, &svc.slug, "shared-call"),
                BTreeSet::new(),
            )],
        )],
    )
    .await?;
    stores
        .instance()
        .create_without_authorization(&Instance {
            scope: Scope::User(owner),
            slug: slug("my-shared"),
            service_slug: Some(svc.slug.clone()),
            authorization: None,
            scopes: vec![],
            audience: None,
            bound_origin: Origin::of(&svc.base_url)?,
        })
        .await?;
    let ep = endpoint(
        Scope::User(owner),
        "ep-mine",
        vec![EndpointItem::Instance(slug("my-shared"))],
    );
    stores.endpoint().create(&ep).await?;
    let plan = build_plan(&stores, Scope::User(owner), &ep.slug).await?;
    assert!(plan.tool("shared-call").is_some());
    db.teardown().await
}

/// "The space never calls anything personal" — even when a forged `endpoint_items` row points a
/// space endpoint at a personal instance, the plan refuses it.
#[tokio::test]
async fn a_forged_space_item_naming_a_personal_instance_fails_the_plan() -> Result<()> {
    let Some((db, stores, owner)) = setup().await? else {
        return Ok(());
    };
    let personal = seeded(&stores, Scope::User(owner), "svc-personal", true).await?;
    let ep = endpoint(Scope::Space, "ep-space", vec![]);
    common::versions::put(&stores, owner, vec![common::versions::endpoint(&ep)]).await?;
    sql(
        &db,
        &format!(
            "INSERT INTO endpoint_items (endpoint_id, position, kind, instance_id) \
             SELECT e.id, 0, 'instance', i.id FROM endpoints e, instances i \
             WHERE e.slug = 'ep-space' AND i.slug = '{personal}'"
        ),
    )
    .await?;
    let err = build_plan(&stores, Scope::Space, &ep.slug)
        .await
        .unwrap_err();
    assert!(matches!(err, ResolveError::ScopeRule { .. }), "{err:?}");
    db.teardown().await
}

/// A space instance whose authorization was swapped for a personal one behind the store's back,
/// and a personal instance over another user's authorization: both refused at plan time.
#[tokio::test]
async fn a_forged_authorization_binding_fails_the_plan() -> Result<()> {
    let Some((db, stores, owner)) = setup().await? else {
        return Ok(());
    };
    let other = db.create_user().await?;
    let space_inst = seeded_space(&stores, owner, "svc-space-x").await?;
    let mine = seeded(&stores, Scope::User(owner), "svc-mine-x", true).await?;
    let space_ep = endpoint(
        Scope::Space,
        "ep-forged-space",
        vec![EndpointItem::Instance(space_inst.clone())],
    );
    common::versions::put(&stores, owner, vec![common::versions::endpoint(&space_ep)]).await?;
    for (id, scope) in [("personal-tok", Some(owner)), ("others-tok", Some(other))] {
        let owner_sql = scope.map_or("NULL".to_owned(), |u| format!("'{u}'"));
        sql(
            &db,
            &format!(
                "INSERT INTO authorizations (id, scope_kind, owner_id, slug, kind) \
                 VALUES (gen_random_uuid(), 'user', {owner_sql}, '{id}', 'token')"
            ),
        )
        .await?;
    }
    sql(&db, &format!("UPDATE instances SET authorization_id = (SELECT id FROM authorizations WHERE slug = 'personal-tok') WHERE slug = '{space_inst}'")).await?;
    sql(&db, &format!("UPDATE instances SET authorization_id = (SELECT id FROM authorizations WHERE slug = 'others-tok') WHERE slug = '{mine}'")).await?;

    let err = build_plan(&stores, Scope::Space, &space_ep.slug)
        .await
        .unwrap_err();
    assert!(matches!(err, ResolveError::ScopeRule { .. }), "{err:?}");

    let my_ep = endpoint(
        Scope::User(owner),
        "ep-forged-mine",
        vec![EndpointItem::Instance(mine)],
    );
    stores.endpoint().create(&my_ep).await?;
    let err = build_plan(&stores, Scope::User(owner), &my_ep.slug)
        .await
        .unwrap_err();
    assert!(matches!(err, ResolveError::ScopeRule { .. }), "{err:?}");
    db.teardown().await
}

/// "An authorization uses an external app of its own scope": a personal `app` authorization
/// forged to point at a space external app never plans (and so never mints with its identity).
#[tokio::test]
async fn a_forged_authorization_over_a_foreign_scope_app_fails_the_plan() -> Result<()> {
    let Some((db, stores, owner)) = setup().await? else {
        return Ok(());
    };
    let mine = seeded(&stores, Scope::User(owner), "svc-app-x", true).await?;
    common::versions::put(
        &stores,
        owner,
        vec![common::versions::external_app(
            &switchyard::model::ExternalApp {
                scope: Scope::Space,
                slug: slug("space-app"),
                issuer: "https://idp.example.com".parse()?,
                client_id: "c".into(),
                client_auth: switchyard::model::ClientAuth::Secret,
                client_secret: None,
            },
        )],
    )
    .await?;
    sql(
        &db,
        &format!(
            "INSERT INTO authorizations (id, scope_kind, owner_id, slug, kind, flow, external_app_id) \
             SELECT gen_random_uuid(), 'user', '{owner}', 'my-app-auth', 'app', 'client_credentials', id \
             FROM external_apps WHERE slug = 'space-app'"
        ),
    )
    .await?;
    sql(&db, &format!("UPDATE instances SET authorization_id = (SELECT id FROM authorizations WHERE slug = 'my-app-auth') WHERE slug = '{mine}'")).await?;
    let ep = endpoint(
        Scope::User(owner),
        "ep-forged-app",
        vec![EndpointItem::Instance(mine)],
    );
    stores.endpoint().create(&ep).await?;
    let err = build_plan(&stores, Scope::User(owner), &ep.slug)
        .await
        .unwrap_err();
    assert!(matches!(err, ResolveError::ScopeRule { .. }), "{err:?}");
    db.teardown().await
}
