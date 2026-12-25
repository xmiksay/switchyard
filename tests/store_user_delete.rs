//! `UserStore::delete` (`switchyard user delete`) over a user who owns 2b definitions: a personal
//! external app, an authorization over it, an instance bound to that authorization, a script whose
//! manifest lists the instance and an endpoint listing both. The `ON DELETE RESTRICT` references
//! between them must not block deleting the account.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use common::ScratchDb;
use sea_orm::{ConnectionTrait, Statement};

use switchyard::model::{
    Access, Budgets, EndpointDef, EndpointItem, Scope, ScriptDef, Service, Slug,
};
use switchyard::store::Stores;

fn slug(s: &str) -> Slug {
    s.parse().expect("valid slug")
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

async fn count(db: &ScratchDb, table: &str) -> Result<i64> {
    let row = db
        .conn
        .query_one(Statement::from_string(
            db.conn.get_database_backend(),
            format!("SELECT count(*) AS n FROM {table}"),
        ))
        .await?
        .expect("a count row");
    Ok(row.try_get::<i64>("", "n")?)
}

#[tokio::test]
async fn deleting_a_user_removes_their_2b_definitions() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let owner = db.create_user().await?;
    db.create_user().await?;
    let scope = Scope::User(owner);

    let base_url: url::Url = "https://mine.example.com/".parse()?;
    let svc = Service {
        scope,
        slug: slug("svc-mine"),
        base_url,
        origin_allowlist: BTreeSet::new(),
        default_headers: BTreeMap::new(),
        timeout_ms: 5_000,
        max_concurrency: 4,
        rate_limit_per_min: None,
        max_response_bytes: 1_000_000,
    };
    stores.service().create(&svc).await?;
    let inst = common::instance_for(&stores, &svc).await?;

    sql(
        &db,
        &format!(
            "INSERT INTO external_apps (id, scope_kind, owner_id, slug, kind, issuer, client_id, client_auth) \
             VALUES (gen_random_uuid(), 'user', '{owner}', 'my-app', 'oidc', 'https://idp.example.com', 'c', 'secret')"
        ),
    )
    .await?;
    sql(
        &db,
        &format!(
            "INSERT INTO authorizations (id, scope_kind, owner_id, slug, kind, flow, external_app_id) \
             SELECT gen_random_uuid(), 'user', '{owner}', 'my-auth', 'app', 'client_credentials', id \
             FROM external_apps WHERE slug = 'my-app'"
        ),
    )
    .await?;
    sql(&db, &format!("UPDATE instances SET authorization_id = (SELECT id FROM authorizations WHERE slug = 'my-auth') WHERE slug = '{inst}'")).await?;

    let script = ScriptDef {
        scope,
        slug: slug("my-script"),
        source: "()".to_owned(),
        params: vec![],
        instances: BTreeSet::from([inst.clone()]),
        budgets: Budgets::default(),
        description: None,
        endpoints: Default::default(),
        commands: Default::default(),
        agents: Default::default(),
    };
    stores.script().create(&script, &BTreeSet::new()).await?;
    stores
        .endpoint()
        .create(&EndpointDef {
            scope,
            slug: slug("my-ep"),
            items: vec![
                EndpointItem::Instance(inst),
                EndpointItem::Script(script.slug.clone()),
            ],
            write_ceiling: Access::Read,
            budgets: Budgets::default(),
            instructions: None,
            enabled: true,
            aliases: BTreeMap::new(),
        })
        .await?;

    stores.user().delete(owner).await?;

    for table in [
        "endpoints",
        "endpoint_items",
        "scripts",
        "script_instances",
        "instances",
        "authorizations",
        "external_apps",
        "services",
    ] {
        assert_eq!(count(&db, table).await?, 0, "{table} left behind");
    }
    assert_eq!(count(&db, "users").await?, 1, "only the other user remains");
    db.teardown().await
}
