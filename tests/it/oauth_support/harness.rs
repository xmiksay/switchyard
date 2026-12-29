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
