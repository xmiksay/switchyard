//! Delegated and app authorizations on the call path against the mock IdP (roadmap 2b "OBO a
//! token exchange proti mock IdP"): a call runs on the caller's own token — the downstream sees
//! the caller's subject and the instance's scope, never another user's (no cache sharing), a
//! second call in the token's lifetime makes no token request, concurrent cold calls make one,
//! a service token has no user assertion and never falls back to an app identity, and the IdP's
//! refusals come back typed.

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
use serde_json::json;

use delegation_support::{created, setup};
use flow::login_as;

#[tokio::test]
async fn obo_and_token_exchange_run_on_the_callers_own_token() -> Result<()> {
    let Some(d) = setup().await? else {
        return Ok(());
    };
    let alice = login_as(&d.router, &d.idp, "alice", &["member", "admin"])
        .await
        .expect("login");
    d.space_service(&alice).await;

    // A space delegated (OBO) authorization and instance.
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
        "crm-obo",
        "crm-obo-auth",
        &["api://crm/.default"],
        "ep-obo",
    )
    .await;
    let (run, header) = d.whoami(&alice, "ep-obo").await;
    assert_eq!(run["outcome"], json!("ok"), "{run:?}");
    let header = header.expect("a credential was sent");
    assert!(
        header.starts_with("Bearer dt|obo|alice|api://crm/.default|"),
        "{header}"
    );
    assert_eq!(d.idp.grant_calls("obo"), 1);

    // In the token's lifetime: no second token request.
    let (_, again) = d.whoami(&alice, "ep-obo").await;
    assert_eq!(again.as_deref(), Some(header.as_str()));
    assert_eq!(d.idp.grant_calls("obo"), 1, "the minted token is cached");

    // Bob calls the same space endpoint: his own token, never Alice's cached one.
    let bob = login_as(&d.router, &d.idp, "bob", &["member", "admin"])
        .await
        .expect("login");
    let (_, bobs) = d.whoami(&bob, "ep-obo").await;
    let bobs = bobs.expect("bob's credential");
    assert!(bobs.starts_with("Bearer dt|obo|bob|"), "{bobs}");
    assert_eq!(d.idp.grant_calls("obo"), 2);

    // A personal token-exchange authorization over the space service (O2): Alice's own.
    created(
        &d.router,
        &alice,
        "/api/authorizations",
        json!({"slug": "alice-te", "kind": "delegated", "flow": "token_exchange"}),
    )
    .await;
    d.instance_and_endpoint(
        &alice,
        "personal",
        "crm-te",
        "alice-te",
        &["crm.read"],
        "ep-te",
    )
    .await;
    let (run, te) = d.whoami(&alice, "ep-te").await;
    assert_eq!(run["outcome"], json!("ok"), "{run:?}");
    assert!(
        te.expect("te credential")
            .starts_with("Bearer dt|token_exchange|alice|crm.read|")
    );

    // The run records the delegation's subject and the authorization kind, never a token.
    let run_id = run["run_id"].as_str().expect("run id");
    let (detail, calls) = d
        .state
        .stores()
        .run()
        .get(&switchyard::store::RunVisibility::All, run_id.parse()?)
        .await?
        .expect("run");
    assert_eq!(detail.delegation.as_deref(), Some("session"));
    assert_eq!(detail.delegation_subject.as_deref(), Some("alice"));
    assert_eq!(calls[0].auth.as_deref(), Some("delegated/token_exchange"));
    assert_eq!(
        calls[0].instance_slug.as_ref().map(|s| s.as_str()),
        Some("crm-te")
    );
    assert!(!detail.definition_snapshot.to_string().contains("dt|"));

    // Logout ends the grant and forgets every token minted from it.
    let before = d.state.tokens.len();
    let _ = wire::get(&d.router, "/logout", Some(&alice)).await;
    assert!(
        d.state.tokens.len() < before,
        "logout purges the grant's tokens"
    );
    d.db.teardown().await
}

#[tokio::test]
async fn concurrent_cold_calls_make_one_exchange() -> Result<()> {
    let Some(d) = setup().await? else {
        return Ok(());
    };
    let alice = login_as(&d.router, &d.idp, "alice", &["member", "admin"])
        .await
        .expect("login");
    d.space_service(&alice).await;
    created(
        &d.router,
        &alice,
        "/api/authorizations",
        json!({"slug": "obo-many", "kind": "delegated", "flow": "obo"}),
    )
    .await;
    d.instance_and_endpoint(
        &alice,
        "personal",
        "crm-many",
        "obo-many",
        &["api://crm/.default"],
        "ep-many",
    )
    .await;
    let calls: Vec<_> = (0..10).map(|_| d.whoami(&alice, "ep-many")).collect();
    for (run, header) in futures::future::join_all(calls).await {
        assert_eq!(run["outcome"], json!("ok"), "{run:?}");
        assert!(header.expect("header").contains("|alice|"));
    }
    assert_eq!(d.idp.grant_calls("obo"), 1, "single-flight per key");
    d.db.teardown().await
}

#[tokio::test]
async fn idp_refusals_are_typed_and_a_service_token_never_falls_back() -> Result<()> {
    let Some(d) = setup().await? else {
        return Ok(());
    };
    let alice = login_as(&d.router, &d.idp, "alice", &["member", "admin"])
        .await
        .expect("login");
    d.space_service(&alice).await;
    created(
        &d.router,
        &alice,
        "/api/authorizations",
        json!({"slug": "obo-err", "kind": "delegated", "flow": "obo"}),
    )
    .await;
    d.instance_and_endpoint(
        &alice,
        "personal",
        "crm-err",
        "obo-err",
        &["api://crm/.default"],
        "ep-err",
    )
    .await;

    d.idp.set_exchange_error(Some((
        "interaction_required",
        Some("{\"access_token\":{\"acrs\":{\"essential\":true}}}"),
    )));
    let (run, header) = d.whoami(&alice, "ep-err").await;
    assert_eq!(run["outcome"], json!("error"));
    assert!(header.is_none(), "nothing reached the upstream");
    let errors = d.run_errors(run["run_id"].as_str().unwrap()).await;
    assert_eq!(
        errors[0]["error"]["kind"],
        json!("interaction_required"),
        "{errors}"
    );
    assert!(
        errors[0]["error"]["claims"]
            .as_str()
            .unwrap()
            .contains("acrs")
    );

    d.idp.set_exchange_error(Some(("consent_required", None)));
    let (run, _) = d.whoami(&alice, "ep-err").await;
    let errors = d.run_errors(run["run_id"].as_str().unwrap()).await;
    assert_eq!(
        errors[0]["error"]["kind"],
        json!("consent_required"),
        "{errors}"
    );
    assert_eq!(errors[0]["error"]["app"], json!("login"));
    assert_eq!(errors[0]["error"]["scope"], json!("api://crm/.default"));
    d.idp.set_exchange_error(None);

    // A service token carries no user assertion: the delegated call fails, never sent unauthenticated
    // and never as an app.
    let user_id = d
        .state
        .stores()
        .user()
        .get_by_oidc_identity(&d.idp.base_url, "alice")
        .await?
        .expect("alice")
        .id;
    let token = d
        .state
        .stores()
        .service_token()
        .mint(user_id, "t".into(), None, Default::default(), false)
        .await?;
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                      "params": {"name": "whoami-crm-err", "arguments": {}}});
    let (status, _, bytes) = wire::post_json(
        &d.router,
        "/mcp/ep-err",
        body.to_string().into_bytes(),
        Some(&token.plaintext),
    )
    .await;
    assert!(status.is_success(), "{}", String::from_utf8_lossy(&bytes));
    let filter = switchyard::store::RunFilter {
        scope: None,
        endpoint_slug: Some("ep-err".parse()?),
        status: None,
        outcome: None,
        limit: 10,
        offset: 0,
    };
    let runs = d
        .state
        .stores()
        .run()
        .list(&switchyard::store::RunVisibility::All, &filter)
        .await?;
    let newest = runs.first().expect("a run");
    let errors = d.run_errors(&newest.id.to_string()).await;
    assert_eq!(
        errors[0]["error"]["kind"],
        json!("no_user_assertion"),
        "{errors}"
    );
    d.db.teardown().await
}

#[tokio::test]
async fn an_app_authorization_uses_client_credentials() -> Result<()> {
    let Some(d) = setup().await? else {
        return Ok(());
    };
    let alice = login_as(&d.router, &d.idp, "alice", &["member", "admin"])
        .await
        .expect("login");
    d.space_service(&alice).await;
    created(&d.router, &alice, "/api/external_apps", json!({"slug": "crm-app", "issuer": d.idp.base_url, "client_id": "crm-client", "client_secret": "app-secret"})).await;
    created(
        &d.router,
        &alice,
        "/api/authorizations",
        json!({"slug": "crm-cc", "kind": "app", "app": "crm-app"}),
    )
    .await;
    d.instance_and_endpoint(
        &alice,
        "personal",
        "crm-app-inst",
        "crm-cc",
        &["crm/.default"],
        "ep-app",
    )
    .await;
    let (run, header) = d.whoami(&alice, "ep-app").await;
    assert_eq!(run["outcome"], json!("ok"), "{run:?}");
    assert!(
        header
            .expect("header")
            .starts_with("Bearer dt|cc|app:crm-client|crm/.default|")
    );
    let (_, _) = d.whoami(&alice, "ep-app").await;
    assert_eq!(d.idp.grant_calls("client_credentials"), 1, "cached");
    d.db.teardown().await
}
