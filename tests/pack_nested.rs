//! Roadmap 2d over packs: an endpoint nesting another imports in dependency order — the nested
//! one first — whatever order the slugs sort in. Skipped without `TEST_DATABASE_URL`.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result};

use switchyard::model::{EndpointItem, Scope, Slug};
use switchyard::pack::{self, Pack, PackEndpoint, PackEndpointItem};
use switchyard::store::Stores;

use common::ScratchDb;

fn slug(s: &str) -> Slug {
    s.parse().expect("valid slug")
}

fn endpoint(items: Vec<PackEndpointItem>) -> PackEndpoint {
    PackEndpoint {
        items,
        write_ceiling: "read".into(),
        budgets: Default::default(),
        instructions: None,
        enabled: true,
        aliases: Default::default(),
        v1: Default::default(),
    }
}

/// `alpha` nests `beta`: `alpha` sorts first, so only the dependency order can import it.
fn nesting_pack() -> Pack {
    Pack {
        version: pack::PACK_VERSION,
        services: BTreeMap::new(),
        api_calls: BTreeMap::new(),
        instances: BTreeMap::new(),
        scripts: BTreeMap::new(),
        commands: BTreeMap::new(),
        skills: Default::default(),
        agents: Default::default(),
        endpoints: BTreeMap::from([
            (
                "alpha".to_owned(),
                endpoint(vec![PackEndpointItem::Endpoint("beta".to_owned())]),
            ),
            ("beta".to_owned(), endpoint(Vec::new())),
        ]),
        tags: BTreeSet::new(),
    }
}

async fn assert_nested(stores: &Stores, scope: Scope) -> Result<()> {
    let alpha = stores
        .endpoint()
        .get(scope, &slug("alpha"))
        .await?
        .context("alpha was imported")?;
    assert_eq!(alpha.items, vec![EndpointItem::Endpoint(slug("beta"))]);
    assert!(stores.endpoint().get(scope, &slug("beta")).await?.is_some());
    Ok(())
}

#[tokio::test]
async fn a_personal_pack_nesting_a_later_endpoint_imports() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let user = db.create_user().await?;
    let scope = Scope::User(user);
    pack::import(&stores, &nesting_pack(), false, scope, Some(user)).await?;
    assert_nested(&stores, scope).await?;
    db.teardown().await
}

#[tokio::test]
async fn a_space_pack_nesting_a_later_endpoint_imports_and_approves() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let admin = db.create_user_with(&["member", "admin"]).await?;
    pack::import(&stores, &nesting_pack(), false, Scope::Space, Some(admin)).await?;
    common::versions::approve_all(&stores, admin).await?;
    assert_nested(&stores, Scope::Space).await?;
    db.teardown().await
}
