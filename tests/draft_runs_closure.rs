//! Roadmap 2c, O2: an instance whose authorization or external app has a pending change is not
//! approved, even when the instance and its service are unchanged — a draft never mints with the
//! unapproved configuration. Skipped without `TEST_DATABASE_URL`.

mod common;
mod fixture;

#[path = "oidc_support/flow.rs"]
mod flow;
#[path = "oidc_support/idp.rs"]
mod idp;
#[path = "oidc_support/idp_grants.rs"]
mod idp_grants;
#[path = "oauth_support/wire.rs"]
mod wire;

mod delegation_support;
mod draft_support;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use delegation_support::{D, call, created, setup};
use draft_support::{draft_probe, run_probe, world};
use flow::login_as;

async fn put_authorization(d: &D, cookie: &str, slug: &str, body: Value) {
    let (status, resp) = call(
        &d.router,
        cookie,
        Method::PUT,
        &format!("/api/authorizations/{slug}"),
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resp:?}");
    assert!(resp["pending"].is_object(), "a draft: {resp:?}");
}

fn assert_refused(run: &Value, reason: &str) {
    assert_eq!(
        run["value"]["kind"],
        json!("unapproved_instance"),
        "{run:?}"
    );
    assert_eq!(run["value"]["reason"], json!(reason), "{run:?}");
}

#[tokio::test]
async fn a_modified_authorization_makes_its_instance_unapproved() -> Result<()> {
    let Some(d) = setup().await? else {
        return Ok(());
    };
    let alice = world(&d).await;
    // The admin proposes switching the approved delegated authorization to the application.
    put_authorization(
        &d,
        &alice,
        "crm-obo-auth",
        json!({"kind": "app", "app": "crm-app"}),
    )
    .await;

    // Carol may call ep-obo; her draft over the unchanged instance must not use the app identity.
    let carol = login_as(
        &d.router,
        &d.idp,
        "carol",
        &["member", "editor", "endpoint.ep-obo.call"],
    )
    .await
    .expect("login");
    draft_probe(&d, &carol, "crm-obo", "whoami").await;
    let (status, run) = run_probe(&d, &carol).await;
    assert_eq!(status, StatusCode::OK, "{run:?}");
    assert_refused(&run, "unapproved_application");
    assert_eq!(d.idp.grant_calls("client_credentials"), 0, "nothing minted");
    d.db.teardown().await
}

#[tokio::test]
async fn an_authorization_repointed_at_a_new_app_is_never_used() -> Result<()> {
    let Some(d) = setup().await? else {
        return Ok(());
    };
    let alice = world(&d).await;
    created(
        &d.router,
        &alice,
        "/api/external_apps",
        json!({"slug": "crm-app2", "scope": "space", "issuer": d.idp.base_url,
               "client_id": "other-client", "client_secret": "other-secret"}),
    )
    .await;
    put_authorization(
        &d,
        &alice,
        "crm-cc",
        json!({"kind": "app", "app": "crm-app2"}),
    )
    .await;

    let carol = login_as(
        &d.router,
        &d.idp,
        "carol",
        &["member", "editor", "endpoint.ep-app.call"],
    )
    .await
    .expect("login");
    draft_probe(&d, &carol, "crm-app-inst", "whoami").await;
    let (status, run) = run_probe(&d, &carol).await;
    assert_eq!(status, StatusCode::OK, "{run:?}");
    assert_refused(&run, "unapproved_authorization");
    assert_eq!(d.idp.grant_calls("client_credentials"), 0, "nothing minted");
    d.db.teardown().await
}
