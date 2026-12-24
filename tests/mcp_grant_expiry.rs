//! A grant round that comes back after its consent request expired (a long interactive IdP
//! login, or a replayed flow cookie — unsigned, with no server-side age) mints no MCP grant and
//! issues no code: the callback applies the consent screen's liveness rule.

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
use axum::http::Method;

use delegation_support::{Outcome, authorize_with, call, register_client, setup};
use flow::login_as;

#[tokio::test]
async fn a_round_returning_after_the_consent_request_expired_is_denied() -> Result<()> {
    let Some(d) = setup().await? else {
        return Ok(());
    };
    let alice = login_as(&d.router, &d.idp, "alice", &["member"])
        .await
        .expect("login");
    let client = register_client(&d.router).await;
    let (_, challenge) = wire::pkce_pair();
    let outcome = authorize_with(
        &d.router,
        &d.idp.base_url,
        &alice,
        &client,
        &challenge,
        None,
        Some(&d.db),
    )
    .await;
    assert!(
        matches!(outcome, Outcome::Error(ref e) if e == "access_denied"),
        "{outcome:?}"
    );
    let (_, grants) = call(&d.router, &alice, Method::GET, "/api/grants?kind=mcp", None).await;
    assert_eq!(grants.as_array().map(Vec::len), Some(0), "{grants}");
    d.db.teardown().await
}
