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
mod draft_support;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::json;

use delegation_support::{call, created, setup};
use draft_support::{draft_probe, edit_service, probe, run_probe, world};
use flow::login_as;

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
    assert_eq!(run["outcome"], json!("error"), "{run:?}");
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
    assert_eq!(run["outcome"], json!("ok"), "{run:?}");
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
    assert_eq!(run["outcome"], json!("ok"), "{run:?}");
    assert!(
        header
            .expect("header")
            .starts_with("Bearer dt|cc|app:crm-client|")
    );
    d.db.teardown().await
}

/// `probe(method)` marked by `who`: an edit of its own, so saving it takes the draft over.
fn edited(who: &str, method: &str) -> serde_json::Value {
    let mut body = probe(method);
    let source = body["source"].as_str().unwrap_or_default().to_owned();
    body["source"] = json!(format!("// {who}\n{source}"));
    body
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
    draft_probe(&d, &ed, "crm-app-inst", "whoami").await;
    let (status, run) = run_probe(&d, &ed).await;
    assert_eq!(status, StatusCode::OK, "{run:?}");
    assert_eq!(run["value"]["kind"], json!("draft_call_denied"), "{run:?}");
    assert_eq!(d.idp.grant_calls("client_credentials"), 0);

    let carol = login_as(
        &d.router,
        &d.idp,
        "carol",
        &["member", "editor", "endpoint.ep-app.call"],
    )
    .await
    .expect("login");
    // An unchanged re-save does not take the draft over (four-eyes relies on that).
    let (status, resp) = call(
        &d.router,
        &carol,
        Method::PUT,
        "/api/scripts/probe",
        Some(probe("whoami")),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resp:?}");
    let (status, _) = run_probe(&d, &carol).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "still Ed's draft");

    // With `call` on an approved endpoint offering it, her own edit of the draft runs.
    let (status, resp) = call(
        &d.router,
        &carol,
        Method::PUT,
        "/api/scripts/probe",
        Some(edited("carol", "whoami")),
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
        Some(edited("alice", "poke")),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resp:?}");
    let (_, run) = run_probe(&d, &alice).await;
    assert_eq!(run["value"], json!({"poked": true}), "{run:?}");
    d.db.teardown().await
}

#[tokio::test]
async fn a_scripts_manifest_instance_is_not_callable_from_a_draft() -> Result<()> {
    let Some(d) = setup().await? else {
        return Ok(());
    };
    let alice = world(&d).await;
    // ep-wrap lists only a script whose manifest reaches an app instance; it exposes no tool on
    // that instance, so `call` on ep-wrap runs only the script's fixed logic (definer rights).
    created(
        &d.router,
        &alice,
        "/api/instances",
        json!({"slug": "crm-hidden", "scope": "space", "service": "crm",
               "authorization": "crm-cc", "scopes": ["crm/.default"]}),
    )
    .await;
    let mut wrapper = draft_support::probe_on("crm-hidden", "whoami");
    wrapper["slug"] = json!("wrapper");
    wrapper["scope"] = json!("space");
    created(&d.router, &alice, "/api/scripts", wrapper).await;
    created(
        &d.router,
        &alice,
        "/api/endpoints",
        json!({"slug": "ep-wrap", "scope": "space", "write_ceiling": "write",
               "items": [{"script": "wrapper"}]}),
    )
    .await;
    d.approve_all(&alice).await;

    let ed = login_as(
        &d.router,
        &d.idp,
        "ed",
        &["member", "editor", "endpoint.ep-wrap.call"],
    )
    .await
    .expect("login");
    draft_probe(&d, &ed, "crm-hidden", "whoami").await;
    let (status, run) = run_probe(&d, &ed).await;
    assert_eq!(status, StatusCode::OK, "{run:?}");
    assert_eq!(run["value"]["kind"], json!("draft_call_denied"), "{run:?}");
    assert_eq!(d.idp.grant_calls("client_credentials"), 0, "nothing minted");
    d.db.teardown().await
}
