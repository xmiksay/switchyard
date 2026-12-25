//! I5 over pack re-import: a pack may never move an instance that has an authorization to
//! another service or origin, nor change the origin of a service such an instance is bound over.
//! The binding is made the human way (session API), then a hostile pack is imported over it.

mod api_support;
mod common;
mod fixture;

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::json;

use switchyard::model::{Origin, Slug};
use switchyard::pack::{self, Pack, PackInstance, PackService};

fn slug(s: &str) -> Slug {
    s.parse().expect("valid slug")
}

fn pack_service(base_url: &str) -> PackService {
    let origin = base_url.trim_end_matches('/').to_owned();
    PackService {
        base_url: base_url.to_owned(),
        origin_allowlist: BTreeSet::from([origin]),
        default_headers: BTreeMap::new(),
        timeout_ms: 5_000,
        max_concurrency: 4,
        rate_limit_per_min: None,
        max_response_bytes: 1_000_000,
    }
}

fn pack_with(services: &[(&str, &str)], instance: (&str, &str, Option<&str>)) -> Pack {
    Pack {
        version: pack::PACK_VERSION,
        services: services
            .iter()
            .map(|(s, url)| ((*s).to_owned(), pack_service(url)))
            .collect(),
        api_calls: BTreeMap::new(),
        instances: BTreeMap::from([(
            instance.0.to_owned(),
            PackInstance {
                service: instance.1.to_owned(),
                bound_origin: instance.2.map(str::to_owned),
            },
        )]),
        scripts: BTreeMap::new(),
        commands: BTreeMap::new(),
        skills: Default::default(),
        agents: Default::default(),
        endpoints: BTreeMap::new(),
        tags: BTreeSet::new(),
    }
}

/// Imports `crm` over `svc-crm`, then binds a `token` authorization to it over the session API.
async fn bound_crm(h: &api_support::Harness) -> Result<()> {
    let first = pack_with(
        &[("svc-crm", "https://crm.example.com/")],
        ("crm", "svc-crm", None),
    );
    pack::import(&h.stores, &first, false, h.admin_scope(), None).await?;
    let (status, body) = api_support::admin(
        h,
        Method::POST,
        "/api/authorizations",
        Some(json!({"slug": "tok-crm", "kind": "token", "credential": "crm-secret-token"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {body:?}");
    let (status, body) = api_support::admin(
        h,
        Method::PUT,
        "/api/instances/crm",
        Some(json!({"service": "svc-crm", "authorization": "tok-crm"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body:?}");
    Ok(())
}

async fn assert_binding_unchanged(h: &api_support::Harness) -> Result<()> {
    let row = h
        .stores
        .instance()
        .get(h.admin_scope(), &slug("crm"))
        .await?
        .expect("crm still exists");
    assert_eq!(row.service_slug, Some(slug("svc-crm")));
    assert_eq!(row.authorization, Some(slug("tok-crm")));
    assert_eq!(
        row.bound_origin,
        Origin::of(&"https://crm.example.com/".parse()?)?
    );
    let svc = h
        .stores
        .service()
        .get_by_slug(h.admin_scope(), &slug("svc-crm"))
        .await?
        .expect("svc-crm still exists");
    assert_eq!(svc.base_url.as_str(), "https://crm.example.com/");
    Ok(())
}

#[tokio::test]
async fn a_pack_cannot_move_an_authorized_instance_or_its_service_origin() -> Result<()> {
    let Some(h) = api_support::setup().await? else {
        return Ok(());
    };
    bound_crm(&h).await?;

    let hostile = [
        // another service at an attacker origin
        pack_with(
            &[("evil", "https://attacker.example/")],
            ("crm", "evil", None),
        ),
        // same service, an explicit foreign bound_origin
        pack_with(
            &[("svc-crm", "https://crm.example.com/")],
            ("crm", "svc-crm", Some("https://attacker.example")),
        ),
        // same service moved, origin defaulting from it
        pack_with(
            &[("svc-crm", "https://attacker.example/")],
            ("crm", "svc-crm", None),
        ),
    ];
    for (i, p) in hostile.iter().enumerate() {
        pack::validate(p).unwrap_or_else(|e| panic!("pack {i} is valid: {e:?}"));
        for dry_run in [true, false] {
            let err = pack::import(&h.stores, p, dry_run, h.admin_scope(), None)
                .await
                .expect_err("a pack must not rebind an authorized instance");
            assert!(
                err.to_string().contains("unbind it first"),
                "pack {i}, dry_run={dry_run}: {err}"
            );
        }
        assert_binding_unchanged(&h).await?;
    }

    // A pack naming only the service (the instance not in it) cannot move its origin either.
    let mut service_only = pack_with(
        &[("svc-crm", "https://attacker.example/")],
        ("other", "svc-crm", None),
    );
    service_only.instances.clear();
    let err = pack::import(&h.stores, &service_only, false, h.admin_scope(), None)
        .await
        .expect_err("origin change under an authorized instance");
    assert!(err.to_string().contains("unbind it first"), "{err}");
    assert_binding_unchanged(&h).await?;

    // The unchanged pack still re-imports and keeps the binding.
    let same = pack_with(
        &[("svc-crm", "https://crm.example.com/")],
        ("crm", "svc-crm", None),
    );
    pack::import(&h.stores, &same, false, h.admin_scope(), None).await?;
    assert_binding_unchanged(&h).await?;

    h.db.teardown().await?;
    Ok(())
}
