//! `pack::import`'s tests against a scratch database.

use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::pack::{
    PackApiCall, PackEndpoint, PackEndpointItem, PackInstance, PackPagination, PackService,
};
use crate::store::test_support::ScratchDb;

fn service(name: &str) -> PackService {
    PackService {
        base_url: format!("https://{name}.example.com/"),
        origin_allowlist: BTreeSet::from([format!("https://{name}.example.com")]),
        default_headers: BTreeMap::new(),
        timeout_ms: 5_000,
        max_concurrency: 4,
        rate_limit_per_min: None,
        max_response_bytes: 1_000_000,
    }
}

fn basic_pack() -> Pack {
    let mut pack = Pack {
        version: super::super::PACK_VERSION,
        services: BTreeMap::from([("svc-import".to_owned(), service("svc-import"))]),
        api_calls: BTreeMap::from([(
            "call-import".to_owned(),
            PackApiCall {
                service: "svc-import".to_owned(),
                method: "GET".to_owned(),
                path_template: "/things".to_owned(),
                query_fixed: BTreeMap::new(),
                body_template: None,
                access: "read".to_owned(),
                idempotent: true,
                projection: None,
                pagination: PackPagination::None,
                timeout_ms: None,
                max_response_bytes: None,
                params: Vec::new(),
                tags: BTreeSet::from(["expose".to_owned()]),
                description: Some("Fetch every thing.".to_owned()),
            },
        )]),
        instances: BTreeMap::from([(
            "inst-import".to_owned(),
            PackInstance {
                service: "svc-import".to_owned(),
                bound_origin: None,
            },
        )]),
        scripts: BTreeMap::new(),
        commands: BTreeMap::new(),
        skills: Default::default(),
        agents: Default::default(),
        endpoints: BTreeMap::from([(
            "ep-import".to_owned(),
            PackEndpoint {
                items: vec![PackEndpointItem::Instance("inst-import".to_owned())],
                write_ceiling: "read".to_owned(),
                budgets: Default::default(),
                instructions: None,
                enabled: true,
                aliases: BTreeMap::new(),
                v1: Default::default(),
            },
        )]),
        tags: BTreeSet::from(["expose".to_owned()]),
    };
    // Keep `validate`'s tag-vocabulary check happy without pulling it into every test here.
    pack.tags = BTreeSet::from(["expose".to_owned()]);
    pack
}

#[tokio::test]
async fn dry_run_classifies_but_writes_nothing() {
    let Some(db) = ScratchDb::create().await.expect("scratch db") else {
        eprintln!("skipping: TEST_DATABASE_URL not set");
        return;
    };
    let stores = db.stores();
    let scope = crate::model::Scope::User(db.create_user().await.unwrap());
    let pack = basic_pack();

    let report = import(&stores, &pack, true, scope, None).await.unwrap();
    assert_eq!(
        report.services,
        vec![("svc-import".to_owned(), ImportChange::Created)]
    );
    assert_eq!(
        report.api_calls,
        vec![("call-import".to_owned(), ImportChange::Created)]
    );

    assert!(
        stores
            .service()
            .get_by_slug(scope, &"svc-import".parse().unwrap())
            .await
            .unwrap()
            .is_none()
    );

    db.teardown().await.unwrap();
}

#[tokio::test]
async fn a_slug_held_by_another_user_is_a_conflict_even_in_a_dry_run() {
    let Some(db) = ScratchDb::create().await.expect("scratch db") else {
        eprintln!("skipping: TEST_DATABASE_URL not set");
        return;
    };
    let stores = db.stores();
    let alice = crate::model::Scope::User(db.create_user().await.unwrap());
    let bob = crate::model::Scope::User(db.create_user().await.unwrap());
    let pack = basic_pack();
    import(&stores, &pack, false, alice, None).await.unwrap();

    for dry_run in [true, false] {
        let err = import(&stores, &pack, dry_run, bob, None)
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("already taken"),
            "dry_run={dry_run}: {err}"
        );
    }
    let err = import(&stores, &pack, true, crate::model::Scope::Space, None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("already taken"), "{err}");
    assert!(
        stores
            .service()
            .get_by_slug(bob, &"svc-import".parse().unwrap())
            .await
            .unwrap()
            .is_none(),
        "nothing was written for bob"
    );

    db.teardown().await.unwrap();
}

#[tokio::test]
async fn a_real_import_is_idempotent() {
    let Some(db) = ScratchDb::create().await.expect("scratch db") else {
        eprintln!("skipping: TEST_DATABASE_URL not set");
        return;
    };
    let stores = db.stores();
    let scope = crate::model::Scope::User(db.create_user().await.unwrap());
    let pack = basic_pack();

    let first = import(&stores, &pack, false, scope, None).await.unwrap();
    assert!(!first.is_idempotent_no_op());

    let second = import(&stores, &pack, false, scope, None).await.unwrap();
    assert!(
        second.is_idempotent_no_op(),
        "re-import must classify everything Unchanged"
    );

    db.teardown().await.unwrap();
}
