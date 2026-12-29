//! Shared setup for the `oauth` and `oauth_flow` tests (`crate::oauth_harness`); the
//! dependency-free transport helpers are `crate::wire`.

use std::collections::BTreeSet;
use std::sync::Arc;

use anyhow::Result;
use axum::Router;
use serde_json::json;

use switchyard::config::Config;
use switchyard::pack::{self, Pack};
use switchyard::resolve::PlanCache;
use switchyard::server::auth::SESSION_COOKIE_NAME;
use switchyard::server::{self, AppState};
use switchyard::store::{NewUser, Stores};

use crate::common::ScratchDb;
use crate::fixture::harness::loopback_pool;
use crate::fixture::{Behavior, Fixture};
use switchyard::model::Scope;

pub const REDIRECT_URI: &str = "http://client.example/callback";

pub struct Harness {
    pub db: ScratchDb,
    pub stores: Stores,
    pub router: Router,
    pub cfg: Config,
    /// The patched, validated demo pack — not yet imported for anyone. Ownership is per-user
    /// now, so importing it happens in [`login_cookie`], under whichever user is signing in for
    /// that test, rather than here under some owner no login could ever match.
    pub demo: Pack,
}

/// A scratch DB pointed at a running fixture (so a round trip can prove a token minted here is
/// actually usable on `/mcp`, exactly like `tests/mcp.rs`) and a router built from
/// `oauth::router()` merged with `mcp::router()`. The demo pack is parsed and patched to the
/// fixture's own address here, but not imported — see [`Harness::demo`]'s own doc.
pub async fn setup() -> Result<Harness> {
    let db = ScratchDb::create().await?;
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());

    let fixture = Fixture::start().await;
    fixture.set(
        "/items/1",
        Behavior::Json(json!({"id": "1", "title": "One"})),
    );
    let text = std::fs::read_to_string("examples/demo.pack.yaml")?;
    let mut demo: Pack = serde_norway::from_str(&text)?;
    let svc = demo
        .services
        .get_mut("demo-api")
        .expect("demo-api in the pack");
    svc.base_url = fixture.base_url().to_string();
    svc.origin_allowlist = BTreeSet::from([fixture.base_url().to_string()]);
    pack::validate(&demo).expect("patched demo pack is still valid");
    // Leak the fixture so its listener outlives `setup` for the duration of the test process
    // — mirrors `tests/mcp.rs`'s own fixture lifetime handling.
    std::mem::forget(fixture);

    let cfg = Config::from_lookup(|k| match k {
        "DATABASE_URL" => Some("postgres://unused/unused".to_owned()),
        "SY_SECRET_KEYS" => Some(switchyard::secret::TEST_SECRET_KEYS.to_owned()),
        "SY_BASE_URL" => Some("http://test.local".to_owned()),
        "SY_ALLOW_LOOPBACK_UPSTREAM" => Some("1".to_owned()),
        // Test users are password accounts, inert with password login off.
        "SY_PASSWORD_LOGIN" => Some("true".to_owned()),
        _ => None,
    })?;
    let state = AppState::new(
        db.conn.clone(),
        Arc::new(cfg.clone()),
        Arc::new(loopback_pool()),
        Arc::new(PlanCache::new()),
    )?;
    let router = Router::new()
        .merge(server::oauth::router())
        .merge(server::mcp::router())
        .with_state(state);

    Ok(Harness {
        db,
        stores,
        router,
        cfg,
        demo,
    })
}

/// Registers a user + browser session directly through the store (setup, not under test),
/// imports `h.demo` owned by that new user (so an OAuth-authenticated call as them can actually
/// reach it — a pack imported under anyone else would be invisible to their session), and
/// returns the `Cookie` header value the OAuth handlers will read.
pub async fn login_cookie(h: &Harness, email: &str) -> Result<String> {
    let user = h
        .stores
        .user()
        .create(NewUser {
            email: email.to_owned(),
            password: switchyard::secret::Secret::for_tests("correct horse battery staple"),
            perms: vec!["member".to_owned()],
        })
        .await?;
    pack::import(&h.stores, &h.demo, false, Scope::User(user.id), None).await?;
    let token = switchyard::server::auth::create_session(
        &h.db.conn,
        user.id,
        None,
        std::time::Duration::from_secs(3600),
    )
    .await?;
    Ok(format!("{SESSION_COOKIE_NAME}={token}"))
}

/// Registers a public (PKCE-only) client allowed both grants, through the store.
pub async fn register_public_client(h: &Harness) -> Result<uuid::Uuid> {
    let (client, _) = h
        .stores
        .oauth()
        .register_client(
            switchyard::store::NewOauthClient {
                client_name: "cc".into(),
                redirect_uris: vec![REDIRECT_URI.into()],
                grant_types: vec!["authorization_code".into(), "refresh_token".into()],
                token_endpoint_auth_method: "none".into(),
                scope: None,
            },
            false,
        )
        .await?;
    Ok(client.id)
}

/// Drives authorize → consent (approve, unless already given) for `client_id` as the session in `cookie` and returns
/// the issued `(code, verifier)`, the code already percent-decoded.
pub async fn authorize_code(
    h: &Harness,
    cookie: &str,
    client_id: uuid::Uuid,
) -> Result<(String, String)> {
    use crate::wire::{get, location, pkce_pair, post_form, qs, urldecode};

    let (verifier, challenge) = pkce_pair();
    let authorize_uri = format!(
        "/oauth/authorize?{}",
        qs(&[
            ("response_type", "code"),
            ("client_id", &client_id.to_string()),
            ("redirect_uri", REDIRECT_URI),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ])
    );
    let (_status, headers, _body) = get(&h.router, &authorize_uri, Some(cookie)).await;
    let mut redirect = location(&headers);
    // A standing consent (an earlier approval) redirects straight back with the code.
    if let Some(request_id) = redirect.strip_prefix("/oauth/consent?request_id=") {
        let form = format!("request_id={request_id}&decision=approve");
        let (_status, headers, _body) =
            post_form(&h.router, "/oauth/consent", &form, Some(cookie)).await;
        redirect = location(&headers);
    }
    let code = redirect
        .split("code=")
        .nth(1)
        .and_then(|rest| rest.split('&').next())
        .ok_or_else(|| anyhow::anyhow!("no code in {redirect}"))?;
    Ok((urldecode(code), verifier))
}
