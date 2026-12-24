//! Roadmap 2c "Hotovo": a draft never uses an unapproved instance with an application
//! authorization (nothing minted, nothing sent — unless its author is an approver/admin, O2), a
//! delegated one runs on the author's own token, and a draft's calls to approved space things are
//! authorized as its author (B1): no `call` right, no call. Skipped without `TEST_DATABASE_URL`.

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

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use delegation_support::{D, call, created, setup};
use flow::login_as;

/// crm (approved) behind an app instance `crm-app-inst` on `ep-app` and a delegated instance
/// `crm-obo` on `ep-obo`, all approved by the admin Alice.
async fn world(d: &D) -> String {
    let alice = login_as(&d.router, &d.idp, "alice", &["member", "admin"])
        .await
        .expect("login");
    d.space_service(&alice).await;
    created(
        &d.router,
        &alice,
        "/api/external_apps",
        json!({"slug": "crm-app", "scope": "space", "issuer": d.idp.base_url,
               "client_id": "crm-client", "client_secret": "app-secret"}),
    )
    .await;
    created(
        &d.router,
        &alice,
        "/api/authorizations",
        json!({"slug": "crm-cc", "scope": "space", "kind": "app", "app": "crm-app"}),
    )
    .await;
    created(
        &d.router,
        &alice,
        "/api/authorizations",
        json!({"slug": "crm-obo-auth", "scope": "space", "kind": "delegated", "flow": "obo"}),
    )
    .await;
    d.instance_and_endpoint(
        &alice,
        "space",
        "crm-app-inst",
        "crm-cc",
        &["crm/.default"],
        "ep-app",
    )
    .await;
    d.instance_and_endpoint(
        &alice,
        "space",
        "crm-obo",
        "crm-obo-auth",
        &["api://crm/.default"],
        "ep-obo",
    )
    .await;
    alice
}

async fn edit_service(d: &D, cookie: &str, timeout_ms: u32) {
    let base = d.fixture.base_url().to_string();
    let origin = base.trim_end_matches('/').to_owned();
    let (status, resp) = call(
        &d.router,
        cookie,
        Method::PUT,
        "/api/services/crm",
        Some(
            json!({"base_url": base, "origin_allowlist": [origin], "timeout_ms": timeout_ms,
                    "max_concurrency": 4, "max_response_bytes": 100000}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resp:?}");
    assert!(resp["pending"].is_object(), "a draft: {resp:?}");
}

#[tokio::test]
async fn an_unapproved_instance_never_runs_on_an_application_authorization() -> Result<()> {
    let Some(d) = setup().await? else {
        return Ok(());
    };
    let alice = world(&d).await;
    let ed = login_as(&d.router, &d.idp, "ed", &["member", "editor"])
        .await
        .expect("login");

    // Ed changes the service: every instance over it is unapproved in his draft.
    edit_service(&d, &ed, 4000).await;
    let (run, header) = d.whoami(&ed, "ep-app").await;
    assert_eq!(run["status"], json!("error"), "{run:?}");
    assert!(
        run["error"]
            .as_str()
            .unwrap_or_default()
            .contains("not approved"),
        "{run:?}"
    );
    assert!(header.is_none(), "nothing reached the upstream");
    assert_eq!(d.idp.grant_calls("client_credentials"), 0, "nothing minted");
    let errors = d
        .run_errors(run["run_id"].as_str().unwrap_or_default())
        .await;
    assert_eq!(
        errors[0]["error"]["kind"],
        json!("unapproved_instance"),
        "{errors:?}"
    );

    // The same change over a delegated instance runs on Ed's own token.
    let (run, header) = d.whoami(&ed, "ep-obo").await;
    assert_eq!(run["status"], json!("ok"), "{run:?}");
    assert!(
        header
            .expect("a credential")
            .starts_with("Bearer dt|obo|ed|")
    );

    // O2: once an admin authored the draft, the application authorization may run.
    edit_service(&d, &alice, 4500).await;
    let (status, _) = call(
        &d.router,
        &ed,
        Method::POST,
        "/api/api_calls/whoami/test",
        Some(json!({"args": {}, "endpoint": "ep-app"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "no longer Ed's draft");
    let (run, header) = d.whoami(&alice, "ep-app").await;
    assert_eq!(run["status"], json!("ok"), "{run:?}");
    assert!(
        header
            .expect("header")
            .starts_with("Bearer dt|cc|app:crm-client|")
    );
    d.db.teardown().await
}

fn probe(method: &str) -> Value {
    let source = format!(
        r#"match api("crm-app-inst", "{method}", #{{}}).await {{ Ok(v) => v, Err(e) => e }}"#
    );
    json!({"source": source, "instances": ["crm-app-inst"]})
}

async fn run_probe(d: &D, cookie: &str) -> (StatusCode, Value) {
    call(
        &d.router,
        cookie,
        Method::POST,
        "/api/scripts/probe/test",
        Some(json!({"args": {}, "endpoint": "ep-draft"})),
    )
    .await
}

#[tokio::test]
async fn a_draft_calls_approved_space_things_as_its_author() -> Result<()> {
    let Some(d) = setup().await? else {
        return Ok(());
    };
    let alice = world(&d).await;
    // A write method on crm, approved; the read-only ep-app does not offer it.
    d.fixture
        .set("/poke", fixture::Behavior::Json(json!({"poked": true})));
    created(
        &d.router,
        &alice,
        "/api/api_calls",
        json!({"slug": "poke", "scope": "space", "service": "crm", "method": "POST",
               "path_template": "/poke", "access": "write"}),
    )
    .await;
    d.approve_all(&alice).await;

    // Ed (no call right) drafts a script over the approved app instance, and its endpoint.
    let ed = login_as(&d.router, &d.idp, "ed", &["member", "editor"])
        .await
        .expect("login");
    let mut body = probe("whoami");
    body["slug"] = json!("probe");
    body["scope"] = json!("space");
    created(&d.router, &ed, "/api/scripts", body).await;
    created(
        &d.router,
        &ed,
        "/api/endpoints",
        json!({"slug": "ep-draft", "scope": "space", "write_ceiling": "write",
               "items": [{"script": "probe"}]}),
    )
    .await;
    let (status, run) = run_probe(&d, &ed).await;
    assert_eq!(status, StatusCode::OK, "{run:?}");
    assert_eq!(run["value"]["kind"], json!("draft_call_denied"), "{run:?}");
    assert_eq!(d.idp.grant_calls("client_credentials"), 0);

    // With `call` on an approved endpoint offering it, the same draft (now hers) runs.
    let carol = login_as(
        &d.router,
        &d.idp,
        "carol",
        &["member", "editor", "endpoint.ep-app.call"],
    )
    .await
    .expect("login");
    let (status, resp) = call(
        &d.router,
        &carol,
        Method::PUT,
        "/api/scripts/probe",
        Some(probe("whoami")),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resp:?}");
    let (status, run) = run_probe(&d, &carol).await;
    assert_eq!(status, StatusCode::OK, "{run:?}");
    assert_eq!(run["value"], json!({"ok": true}), "{run:?}");
    let (status, _) = run_probe(&d, &ed).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "only the current author runs it"
    );

    // A write method above that endpoint's ceiling stays out of reach.
    let (status, resp) = call(
        &d.router,
        &carol,
        Method::PUT,
        "/api/scripts/probe",
        Some(probe("poke")),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resp:?}");
    let (_, run) = run_probe(&d, &carol).await;
    assert_eq!(run["value"]["kind"], json!("draft_call_denied"), "{run:?}");

    // An admin author may call anything in the space.
    let (status, resp) = call(
        &d.router,
        &alice,
        Method::PUT,
        "/api/scripts/probe",
        Some(probe("poke")),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resp:?}");
    let (_, run) = run_probe(&d, &alice).await;
    assert_eq!(run["value"], json!({"poked": true}), "{run:?}");
    d.db.teardown().await
}
