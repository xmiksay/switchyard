//! Slugs are unique per kind across every scope (T8) — a space object that exists only as a
//! pending version holds its slug too, and an approved deletion frees it cleanly. Skipped without
//! `TEST_DATABASE_URL`.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use common::ScratchDb;
use common::versions as v;
use switchyard::model::{Access, ApiCall, ObjectKind, Origin, Pagination, Scope, Service, Slug};
use switchyard::store::Stores;
use switchyard::versioning::{self, DraftChange, DraftError};

fn slug(s: &str) -> Slug {
    s.parse().expect("slug")
}

fn svc(name: &str, scope: Scope) -> Service {
    let base_url: url::Url = format!("https://{name}.example.com/").parse().expect("url");
    Service {
        scope,
        slug: slug(name),
        origin_allowlist: BTreeSet::from([Origin::of(&base_url).expect("origin")]),
        base_url,
        default_headers: BTreeMap::new(),
        timeout_ms: 5_000,
        max_concurrency: 4,
        rate_limit_per_min: None,
        max_response_bytes: 1_000_000,
    }
}

fn call(service: &str, name: &str, scope: Scope) -> ApiCall {
    ApiCall {
        scope,
        slug: slug(name),
        service_slug: slug(service),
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

#[tokio::test]
async fn a_pending_space_slug_cannot_be_taken_personally() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let editor = db.create_user_with(&["member", "editor"]).await?;
    let mallory = db.create_user().await?;
    let mine = Scope::User(mallory);

    // A space draft of service `crm` with api_call `list-things`, not approved.
    let space = svc("crm", Scope::Space);
    let calls = [(call("crm", "list-things", Scope::Space), BTreeSet::new())];
    v::propose(&stores, editor, vec![v::service(&space, &calls)]).await?;

    let err = stores
        .service()
        .create(&svc("crm", mine))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("already taken"), "{err}");

    stores.service().create(&svc("mine", mine)).await?;
    let err = stores
        .api_call()
        .create(&call("mine", "list-things", mine), &BTreeSet::new())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("already taken"), "{err}");
    stores
        .api_call()
        .create(&call("mine", "free-name", mine), &BTreeSet::new())
        .await?;
    db.teardown().await
}

#[tokio::test]
async fn recreating_a_deleted_space_slug_taken_personally_is_a_conflict() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let admin = db.create_user_with(&["member", "admin"]).await?;
    let mallory = db.create_user().await?;

    let space = svc("gone", Scope::Space);
    v::put(&stores, admin, vec![v::service(&space, &[])]).await?;
    v::put(
        &stores,
        admin,
        vec![DraftChange::Delete {
            kind: ObjectKind::Service,
            slug: slug("gone"),
        }],
    )
    .await?;
    stores
        .service()
        .create(&svc("gone", Scope::User(mallory)))
        .await?;

    let err = versioning::propose(&stores, Some(admin), vec![v::service(&space, &[])])
        .await
        .unwrap_err();
    assert!(matches!(err, DraftError::Conflict(_)), "{err}");
    db.teardown().await
}
