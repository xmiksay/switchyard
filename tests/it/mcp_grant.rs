//! The MCP grant (identity §2, roadmap 2b): approving an MCP client runs a separate OIDC round
//! (`prompt=none`, then interactive on `login_required`), stores a grant of that client, and its
//! OAuth tokens delegate through it; a remembered consent reuses the live grant; a foreign
//! subject is `access_denied`; `invalid_grant` and revoke end the client's access; each refresh
//! re-reads the claim; a token bound to one endpoint (RFC 8707) reaches only it.

use crate::common;

use crate::flow;
use crate::wire;

use crate::delegation_support;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use sea_orm::{ConnectionTrait, Statement};
use serde_json::json;

use delegation_support::{
    Outcome, authorize, call, created, mcp_call, oauth_token, register_client, setup,
};
use flow::login_as;

async fn expire_grants(db: &common::ScratchDb) -> Result<()> {
    db.conn
        .execute(Statement::from_string(
            db.conn.get_database_backend(),
            "UPDATE grants SET access_expires_at = now() - interval '1 minute'".to_owned(),
        ))
        .await?;
    Ok(())
}

#[tokio::test]
async fn a_consented_client_delegates_through_its_own_grant_until_revoked() -> Result<()> {
    let d = setup().await?;
    let alice = login_as(&d.router, &d.idp, "alice", &["member", "admin"])
        .await
        .expect("login");
    d.space_service(&alice).await;
    created(
        &d.router,
        &alice,
        "/api/authorizations",
        json!({"slug": "obo", "scope": "space", "kind": "delegated", "flow": "obo"}),
    )
    .await;
    d.instance_and_endpoint(
        &alice,
        "space",
        "crm-obo",
        "obo",
        &["api://crm/.default"],
        "ep-obo",
    )
    .await;

    let token = oauth_token(&d.router, &d.idp.base_url, &alice, None).await;
    let round = d.idp.authorize_queries();
    let last = round.last().expect("an IdP round");
    assert_eq!(last.get("prompt").map(String::as_str), Some("none"));
    assert_eq!(
        last.get("login_hint").map(String::as_str),
        Some("alice@example.com")
    );

    // The grant is the client's own, listed and sealed.
    let (status, grants) = call(&d.router, &alice, Method::GET, "/api/grants?kind=mcp", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        grants["items"].as_array().map(Vec::len),
        Some(1),
        "{grants}"
    );
    assert_eq!(grants["items"][0]["client_name"], json!("claude"));

    // The OAuth token delegates as Alice through the MCP grant.
    let (status, body) = mcp_call(&d.router, &token, "ep-obo", "whoami-crm-obo").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["result"]["isError"].is_null(), "{body}");
    let header = d
        .fixture
        .seen()
        .last()
        .and_then(|r| r.headers.get("authorization").cloned())
        .expect("credential");
    assert!(header.starts_with("Bearer dt|obo|alice|"), "{header}");

    // A remembered consent reuses the live grant: no new IdP round.
    let client = register_client(&d.router).await;
    let rounds = d.idp.authorize_queries().len();
    let (_, challenge) = wire::pkce_pair();
    assert!(matches!(
        authorize(
            &d.router,
            &d.idp.base_url,
            &alice,
            &client,
            &challenge,
            None
        )
        .await,
        Outcome::Code(_)
    ));
    assert_eq!(
        d.idp.authorize_queries().len(),
        rounds + 1,
        "a new client runs its own round"
    );
    assert!(matches!(
        authorize(
            &d.router,
            &d.idp.base_url,
            &alice,
            &client,
            &challenge,
            None
        )
        .await,
        Outcome::Code(_)
    ));
    assert_eq!(
        d.idp.authorize_queries().len(),
        rounds + 1,
        "the remembered consent reuses its grant"
    );

    // Revoking the grant ends the client's tokens at once.
    let id = grants["items"][0]["id"].as_str().expect("id");
    let (status, _) = call(
        &d.router,
        &alice,
        Method::DELETE,
        &format!("/api/grants/{id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = mcp_call(&d.router, &token, "ep-obo", "whoami-crm-obo").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    d.db.teardown().await
}

#[tokio::test]
async fn login_required_retries_interactively_and_a_foreign_subject_is_denied() -> Result<()> {
    let d = setup().await?;
    let alice = login_as(&d.router, &d.idp, "alice", &["member"])
        .await
        .expect("login");
    d.idp.set_login_required_on_prompt_none(true);
    let client = register_client(&d.router).await;
    let (_, challenge) = wire::pkce_pair();
    let before = d.idp.authorize_queries().len();
    assert!(matches!(
        authorize(
            &d.router,
            &d.idp.base_url,
            &alice,
            &client,
            &challenge,
            None
        )
        .await,
        Outcome::Code(_)
    ));
    let rounds = d.idp.authorize_queries();
    assert_eq!(
        rounds.len(),
        before + 2,
        "prompt=none, then one interactive retry"
    );
    assert!(!rounds.last().expect("round").contains_key("prompt"));

    // The IdP signs in someone else: no grant, the client gets access_denied.
    d.idp.set_login_required_on_prompt_none(false);
    d.idp
        .set_identity("mallory", "mallory@example.com", &["member"]);
    let other = register_client(&d.router).await;
    let outcome = authorize(&d.router, &d.idp.base_url, &alice, &other, &challenge, None).await;
    assert!(matches!(outcome, Outcome::Error(ref e) if e == "access_denied"));
    let (_, grants) = call(&d.router, &alice, Method::GET, "/api/grants?kind=mcp", None).await;
    assert_eq!(
        grants["items"].as_array().map(Vec::len),
        Some(1),
        "only the first client's grant"
    );
    d.db.teardown().await
}

#[tokio::test]
async fn a_refresh_rereads_the_claim_and_invalid_grant_ends_access() -> Result<()> {
    let d = setup().await?;
    let alice = login_as(&d.router, &d.idp, "alice", &["member", "admin"])
        .await
        .expect("login");
    d.space_service(&alice).await;
    created(
        &d.router,
        &alice,
        "/api/endpoints",
        json!({"slug": "ep-space", "scope": "space", "items": []}),
    )
    .await;
    d.approve_all(&alice).await;
    let token = oauth_token(&d.router, &d.idp.base_url, &alice, None).await;
    let list = |t: String| {
        let router = d.router.clone();
        async move {
            let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
            let (status, _, bytes) = wire::post_json(
                &router,
                "/mcp/ep-space",
                body.to_string().into_bytes(),
                Some(&t),
            )
            .await;
            (
                status,
                serde_json::from_slice::<serde_json::Value>(&bytes).unwrap_or_default(),
            )
        }
    };
    let (status, body) = list(token.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body["error"].is_null(),
        "an admin reaches the space endpoint: {body}"
    );

    // The IdP drops admin; the next use after the grant's access expired refreshes the claim.
    d.idp.set_perms(&["member"]);
    expire_grants(&d.db).await?;
    let (_, body) = list(token.clone()).await;
    assert_eq!(
        body["error"]["code"],
        json!(-32001),
        "the refreshed claim applies: {body}"
    );

    // invalid_grant at the next refresh: the grant and its OAuth tokens are gone.
    d.idp.set_invalid_grant(true);
    expire_grants(&d.db).await?;
    let (status, _) = list(token).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    d.db.teardown().await
}

#[tokio::test]
async fn a_token_bound_to_one_endpoint_reaches_only_it() -> Result<()> {
    let d = setup().await?;
    let alice = login_as(&d.router, &d.idp, "alice", &["member"])
        .await
        .expect("login");
    for ep in ["ep-a", "ep-b"] {
        created(
            &d.router,
            &alice,
            "/api/endpoints",
            json!({"slug": ep, "items": []}),
        )
        .await;
    }
    let token = oauth_token(
        &d.router,
        &d.idp.base_url,
        &alice,
        Some("http://test.local:8080/mcp/ep-a"),
    )
    .await;
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).to_string();
    let (_, _, a) = wire::post_json(
        &d.router,
        "/mcp/ep-a",
        body.clone().into_bytes(),
        Some(&token),
    )
    .await;
    assert!(serde_json::from_slice::<serde_json::Value>(&a)?["error"].is_null());
    let (_, _, b) = wire::post_json(
        &d.router,
        "/mcp/ep-b",
        body.clone().into_bytes(),
        Some(&token),
    )
    .await;
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&b)?["error"]["code"],
        json!(-32001)
    );
    // Nor the control plane: from there it could write definitions and test-run `ep-b`.
    let test_run = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "script.test", "arguments": {"slug": "x", "endpoint": "ep-b"}}})
    .to_string();
    for req in [body, test_run] {
        let (_, _, cp) = wire::post_json(&d.router, "/mcp", req.into_bytes(), Some(&token)).await;
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&cp)?["error"]["code"],
            json!(-32001),
            "a resource-bound token reaches no control plane"
        );
    }
    d.db.teardown().await
}

/// The consent screen lists an endpoint's delegated instances only to a caller who may call that
/// endpoint: Alice asking for Bob's personal endpoint learns nothing about it.
#[tokio::test]
async fn consent_for_someone_elses_endpoint_shows_no_downstreams() -> Result<()> {
    let d = setup().await?;
    let alice = login_as(&d.router, &d.idp, "alice", &["member", "admin"])
        .await
        .expect("login");
    let bob = login_as(&d.router, &d.idp, "bob", &["member"])
        .await
        .expect("login");
    d.space_service(&alice).await;
    created(
        &d.router,
        &bob,
        "/api/authorizations",
        json!({"slug": "bob-obo", "kind": "delegated", "flow": "obo"}),
    )
    .await;
    d.instance_and_endpoint(&bob, "personal", "bob-crm", "bob-obo", &[], "bob-ep")
        .await;
    let client_id = register_client(&d.router).await;
    let consent_page = |cookie: String| {
        let router = d.router.clone();
        let client_id = client_id.clone();
        async move {
            let query = wire::qs(&[
                ("response_type", "code"),
                ("client_id", &client_id),
                ("redirect_uri", delegation_support::REDIRECT_URI),
                (
                    "code_challenge",
                    "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM",
                ),
                ("code_challenge_method", "S256"),
                ("scope", "mcp"),
                ("resource", "http://test.local:8080/mcp/bob-ep"),
            ]);
            let (_, headers, _) =
                wire::get(&router, &format!("/oauth/authorize?{query}"), Some(&cookie)).await;
            let consent = wire::location(&headers);
            assert!(consent.starts_with("/oauth/consent?"), "{consent}");
            let (_, _, body) = wire::get(&router, &consent, Some(&cookie)).await;
            String::from_utf8(body).expect("utf-8 page")
        }
    };
    let own = consent_page(bob.clone()).await;
    assert!(own.contains("bob-crm (crm)"), "the owner sees it: {own}");
    let foreign = consent_page(alice.clone()).await;
    assert!(
        !foreign.contains("bob-crm") && !foreign.contains("as you"),
        "someone else's endpoint is described to nobody: {foreign}"
    );
    d.db.teardown().await
}

/// #64: `q` on the MCP clients list searches the grant id as well as the client name, so an old
/// `?q=<grant id>` link still finds its grant.
#[tokio::test]
async fn the_grant_list_finds_a_grant_by_its_id() -> Result<()> {
    let d = setup().await?;
    let alice = login_as(&d.router, &d.idp, "alice", &["member"])
        .await
        .expect("login");
    oauth_token(&d.router, &d.idp.base_url, &alice, None).await;
    oauth_token(&d.router, &d.idp.base_url, &alice, None).await;
    let (_, all) = call(&d.router, &alice, Method::GET, "/api/grants", None).await;
    assert_eq!(all["total"], json!(2), "{all}");
    let id = all["items"][1]["id"].as_str().expect("id").to_owned();
    for q in [id.clone(), id[..8].to_uppercase()] {
        let path = format!("/api/grants?q={q}");
        let (status, page) = call(&d.router, &alice, Method::GET, &path, None).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        assert_eq!(page["total"], json!(1), "{q}: {page}");
        assert_eq!(page["items"][0]["id"], json!(id), "{q}: {page}");
    }
    let (_, none) = call(
        &d.router,
        &alice,
        Method::GET,
        "/api/grants?q=ffffffff-0",
        None,
    )
    .await;
    assert_eq!(none["total"], json!(0), "{none}");
    d.db.teardown().await
}
