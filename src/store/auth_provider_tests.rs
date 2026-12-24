use super::*;
use crate::model::{Origin, Service};
use crate::secret::Secret;
use crate::store::test_support::ScratchDb;
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, Set};
use std::collections::{BTreeMap, BTreeSet};

fn sample_service(scope: Scope, slug: &str) -> Service {
    let base_url: url::Url = format!("https://{slug}.example.com/").parse().unwrap();
    Service {
        scope,
        slug: slug.parse().unwrap(),
        base_url: base_url.clone(),
        origin_allowlist: BTreeSet::from([Origin::of(&base_url).unwrap()]),
        default_headers: BTreeMap::new(),
        timeout_ms: 5_000,
        max_concurrency: 4,
        rate_limit_per_min: None,
        max_response_bytes: 1_000_000,
    }
}

fn sample_provider(scope: Scope, service_slug: &Slug, slug: &str) -> AuthProvider {
    AuthProvider {
        scope,
        slug: slug.parse().unwrap(),
        service_slug: service_slug.clone(),
        kind: AuthKind::StaticHeader,
        credential: CredentialSource::Env("SY_CRED_TEST".into()),
        header_name: "Authorization".into(),
        value_template: "Bearer {token}".into(),
        scopes: vec!["read".into()],
        token_url: None,
        bound_origin: "https://svc.example.com".parse().unwrap(),
    }
}

#[tokio::test]
async fn create_get_update_delete_roundtrip() {
    let Some(scratch) = ScratchDb::create().await.expect("scratch db") else {
        eprintln!("skipping: TEST_DATABASE_URL not set");
        return;
    };
    // An env-key credential is a space-only source.
    let scope = Scope::Space;

    let services = crate::store::ServiceStore::new(scratch.db.clone());
    let service = sample_service(scope, "auth-provider-test-svc");
    services.create(&service).await.expect("create service");

    let store = scratch.stores().auth_provider();
    let provider = sample_provider(scope, &service.slug, "primary");
    store.create(&provider).await.expect("create provider");

    let fetched = store
        .get(scope, &service.slug, &provider.slug)
        .await
        .expect("get provider")
        .expect("provider exists");
    assert_eq!(fetched, provider);

    let mut updated = provider.clone();
    updated.header_name = "X-Api-Key".into();
    updated.value_template = "{token}".into();
    store.update(&updated).await.expect("update provider");
    let refetched = store
        .get(scope, &service.slug, &provider.slug)
        .await
        .expect("get provider")
        .expect("provider still exists");
    assert_eq!(refetched, updated);

    store
        .delete(scope, &service.slug, &provider.slug)
        .await
        .expect("delete provider");
    assert!(
        store
            .get(scope, &service.slug, &provider.slug)
            .await
            .expect("get after delete")
            .is_none()
    );

    scratch.teardown().await.expect("teardown");
}

/// The stored-credential path end to end: a value written to the row comes back as the same
/// `Secret`, a provider with no value set round-trips as `Stored(None)` rather than
/// collapsing into an env source, and switching a provider from stored back to env clears
/// the value column instead of leaving a credential behind in the database.
#[tokio::test]
async fn a_stored_credential_roundtrips_and_is_cleared_when_the_source_changes() {
    let Some(scratch) = ScratchDb::create().await.expect("scratch db") else {
        eprintln!("skipping: TEST_DATABASE_URL not set");
        return;
    };
    let scope = crate::model::Scope::User(scratch.create_user().await.expect("create user"));

    let services = crate::store::ServiceStore::new(scratch.db.clone());
    let service = sample_service(scope, "auth-provider-stored-svc");
    services.create(&service).await.expect("create service");

    let store = scratch.stores().auth_provider();
    let mut provider = sample_provider(scope, &service.slug, "stored");
    provider.credential = CredentialSource::Stored(Some(Secret::from_raw("glpat-xyz".into())));
    store.create(&provider).await.expect("create provider");

    let fetched = store
        .get(scope, &service.slug, &provider.slug)
        .await
        .expect("get provider")
        .expect("provider exists");
    assert_eq!(
        fetched, provider,
        "the stored value must survive a round-trip"
    );

    let mut unset = provider.clone();
    unset.credential = CredentialSource::Stored(None);
    store.update(&unset).await.expect("clear the value");
    let refetched = store
        .get(scope, &service.slug, &provider.slug)
        .await
        .expect("get provider")
        .expect("provider still exists");
    assert_eq!(
        refetched.credential,
        CredentialSource::Stored(None),
        "a provider with no value set must not read back as env-backed"
    );

    let mut back_to_env = provider.clone();
    back_to_env.credential = CredentialSource::Env("SY_CRED_TEST".into());
    let err = store.update(&back_to_env).await.unwrap_err();
    assert!(
        matches!(err, StoreError::Conflict(_)),
        "a personal provider must not name an env var: {err:?}"
    );

    scratch.teardown().await.expect("teardown");
}

/// A service has at most one auth provider — enforced both by the friendly `Conflict` check
/// in `create` and, as a backstop against a race, by `ux_auth_providers_service` itself.
#[tokio::test]
async fn a_second_provider_for_the_same_service_is_rejected() {
    let Some(scratch) = ScratchDb::create().await.expect("scratch db") else {
        eprintln!("skipping: TEST_DATABASE_URL not set");
        return;
    };
    let scope = Scope::Space;

    let services = crate::store::ServiceStore::new(scratch.db.clone());
    let service = sample_service(scope, "auth-provider-one-per-service");
    services.create(&service).await.expect("create service");

    let store = scratch.stores().auth_provider();
    let first = sample_provider(scope, &service.slug, "first");
    store.create(&first).await.expect("create first provider");

    let second = sample_provider(scope, &service.slug, "second");
    let err = store.create(&second).await.unwrap_err();
    assert!(
        matches!(err, StoreError::Conflict(_)),
        "expected a Conflict, got {err:?}"
    );

    scratch.teardown().await.expect("teardown");
}

/// identity §8: the column holds `{kid, nonce, ct}`, never the plaintext, and a ciphertext moved
/// into another row does not open there (the row id is in the AAD).
#[tokio::test]
async fn a_stored_credential_is_sealed_and_bound_to_its_row() {
    let Some(scratch) = ScratchDb::create().await.expect("scratch db") else {
        return;
    };
    let scope = Scope::User(scratch.create_user().await.expect("create user"));
    let services = crate::store::ServiceStore::new(scratch.db.clone());
    let store = scratch.stores().auth_provider();
    for (svc, slug) in [("sealed-a-svc", "sealed-a"), ("sealed-b-svc", "sealed-b")] {
        let service = sample_service(scope, svc);
        services.create(&service).await.expect("create service");
        let mut provider = sample_provider(scope, &service.slug, slug);
        provider.credential =
            CredentialSource::Stored(Some(Secret::from_raw(format!("plaintext-{slug}"))));
        store.create(&provider).await.expect("create provider");
    }
    let mut rows = auth_providers::Entity::find()
        .filter(auth_providers::Column::Slug.is_in(["sealed-a", "sealed-b"]))
        .all(&scratch.db)
        .await
        .expect("query");
    rows.sort_by(|x, y| x.slug.cmp(&y.slug));
    let b = rows.pop().expect("row b");
    let a = rows.pop().expect("row a");
    let stored = a.credential_value.clone().expect("sealed value");
    assert!(!stored.to_string().contains("plaintext"), "{stored}");
    assert_eq!(stored["kid"], "test");

    // Move a's ciphertext into b's row: b no longer opens.
    let mut moved: auth_providers::ActiveModel = b.into();
    moved.credential_value = Set(Some(stored));
    moved.update(&scratch.db).await.expect("tamper");
    let err = store
        .get(
            scope,
            &"sealed-b-svc".parse().unwrap(),
            &"sealed-b".parse().unwrap(),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::Malformed(_)), "{err:?}");
    scratch.teardown().await.expect("teardown");
}
