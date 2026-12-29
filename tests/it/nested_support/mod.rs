//! A space for the roadmap 2d tests (`tests/nested_endpoints.rs`, `tests/script_endpoint.rs`,
//! `tests/api_v1.rs`, `tests/run_lifecycle.rs`): service `svc` over the fixture with `get-item`
//! (read), `put-item` (write) and `slow-item` (read, a slow upstream); its instance `svc-inst`;
//! endpoint `b` (read ceiling) listing the instance with `get-item` aliased `fetch`; script
//! `via-b` calling `endpoint("b", tool, #{id})`; and endpoint `a` nesting `b` and listing
//! `via-b`. Everything approved by the admin.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use axum::Router;
use serde_json::{Value, json};
use uuid::Uuid;

use switchyard::config::Config;
use switchyard::model::{
    Access, AliasTarget, ApiCall, Budgets, EndpointDef, EndpointItem, Origin, Pagination, Param,
    ParamLocation, ParamType, Scope, ScriptDef, Service, Slug,
};
use switchyard::resolve::PlanCache;
use switchyard::server::auth::{SESSION_COOKIE_NAME, create_session};
use switchyard::server::{AppState, build_router};
use switchyard::store::{NewUser, Stores};

use crate::common::ScratchDb;
use crate::common::versions;
use crate::fixture::harness::loopback_pool;
use crate::fixture::{Behavior, Fixture};

mod http_calls;

pub fn slug(s: &str) -> Slug {
    s.parse().expect("valid slug")
}

pub struct World {
    pub db: ScratchDb,
    pub stores: Stores,
    pub state: AppState,
    pub router: Router,
    pub fixture: Fixture,
    pub admin_id: Uuid,
    pub admin_cookie: String,
}

/// The world, with `env` overriding the server configuration (`SY_RUN_MAX_DURATION`, …).
pub async fn world(env: &[(&str, &str)]) -> Result<World> {
    let db = ScratchDb::create().await?;
    db.migrate_up().await?;
    let stores = Stores::for_tests(db.conn.clone());
    let fixture = Fixture::start().await;
    fixture.set(
        "/items/1",
        Behavior::Json(json!({"id": "1", "title": "One"})),
    );
    fixture.set("/items", Behavior::Json(json!({"ok": true})));
    fixture.set(
        "/slow",
        Behavior::Delayed {
            delay: Duration::from_millis(1500),
            then: Box::new(Behavior::Json(json!({"slow": true}))),
        },
    );

    let admin_id = db.create_user_with(&["member", "admin"]).await?;
    let cookie = create_session(&db.conn, admin_id, None, Duration::from_secs(3600)).await?;
    seed_space(&stores, admin_id, &fixture).await?;

    let env: BTreeMap<String, String> = env
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    let cfg = Config::from_lookup(|k| match k {
        "DATABASE_URL" => Some("postgres://unused/unused".to_owned()),
        "SY_SECRET_KEYS" => Some(switchyard::secret::TEST_SECRET_KEYS.to_owned()),
        "SY_ALLOW_LOOPBACK_UPSTREAM" => Some("1".to_owned()),
        "SY_PASSWORD_LOGIN" => Some("true".to_owned()),
        other => env.get(other).cloned(),
    })?;
    let state = AppState::new(
        db.conn.clone(),
        Arc::new(cfg),
        Arc::new(loopback_pool()),
        Arc::new(PlanCache::new()),
    )?;
    let router = build_router(state.clone());
    Ok(World {
        db,
        stores,
        state,
        router,
        fixture,
        admin_id,
        admin_cookie: format!("{SESSION_COOKIE_NAME}={cookie}"),
    })
}

fn param(name: &str, location: ParamLocation, required: bool) -> Param {
    Param {
        name: name.to_owned(),
        location,
        ty: ParamType::String,
        required,
        default: None,
        fixed: None,
        enum_values: None,
        description: None,
        position: 0,
    }
}

pub fn call(name: &str, method: http::Method, path: &str, access: Access) -> ApiCall {
    let params = if path.contains("{id}") {
        vec![param("id", ParamLocation::Path, true)]
    } else {
        Vec::new()
    };
    ApiCall {
        scope: Scope::Space,
        slug: slug(name),
        service_slug: slug("svc"),
        method,
        path_template: path.to_owned(),
        query_fixed: BTreeMap::new(),
        body_template: None,
        access,
        idempotent: access == Access::Read,
        projection: None,
        pagination: Pagination::None,
        timeout_ms: None,
        max_response_bytes: None,
        params,
        description: None,
    }
}

pub fn service(fixture: &Fixture) -> Result<Service> {
    let base_url = fixture.base_url();
    Ok(Service {
        scope: Scope::Space,
        slug: slug("svc"),
        base_url: base_url.clone(),
        origin_allowlist: BTreeSet::from([Origin::of(&base_url)?]),
        default_headers: BTreeMap::new(),
        timeout_ms: 30_000,
        max_concurrency: 4,
        rate_limit_per_min: None,
        max_response_bytes: 1_000_000,
    })
}

pub fn calls() -> Vec<(ApiCall, BTreeSet<switchyard::model::Tag>)> {
    vec![
        (
            call("get-item", http::Method::GET, "/items/{id}", Access::Read),
            BTreeSet::new(),
        ),
        (
            call("put-item", http::Method::POST, "/items", Access::Write),
            BTreeSet::new(),
        ),
        (
            call("slow-item", http::Method::GET, "/slow", Access::Read),
            BTreeSet::new(),
        ),
    ]
}

/// A script calling `endpoint(target, tool, #{id})`, declared `read` (issue #52: a read endpoint
/// lists it; every target here offers read tools).
pub fn endpoint_script(scope: Scope, name: &str, target: &str) -> ScriptDef {
    ScriptDef {
        access: Access::Read,
        output_schema: serde_json::json!({}),
        scope,
        slug: slug(name),
        source: format!(
            "match endpoint(\"{target}\", tool, #{{ id: \"1\" }}).await {{ Ok(v) => #{{ ok: v }}, Err(e) => #{{ err: e }} }}"
        ),
        params: vec![param("tool", ParamLocation::Local, true)],
        instances: BTreeSet::new(),
        endpoints: BTreeSet::from([slug(target)]),
        commands: BTreeSet::new(),
        agents: Default::default(),
        budgets: Budgets::default(),
        description: None,
    }
}

pub fn endpoint(scope: Scope, name: &str, items: Vec<EndpointItem>) -> EndpointDef {
    EndpointDef {
        scope,
        slug: slug(name),
        items,
        write_ceiling: Access::Read,
        budgets: Budgets::default(),
        instructions: None,
        enabled: true,
        aliases: BTreeMap::new(),
    }
}

async fn seed_space(stores: &Stores, admin: Uuid, fixture: &Fixture) -> Result<()> {
    let svc = service(fixture)?;
    let inst = versions::instance_over(&svc)?;
    let mut b = endpoint(
        Scope::Space,
        "b",
        vec![EndpointItem::Instance(inst.slug.clone())],
    );
    b.aliases.insert(
        "fetch".to_owned(),
        AliasTarget::Method {
            instance: inst.slug.clone(),
            method: slug("get-item"),
        },
    );
    let a = endpoint(
        Scope::Space,
        "a",
        vec![
            EndpointItem::Endpoint(slug("b")),
            EndpointItem::Script(slug("via-b")),
        ],
    );
    versions::put(
        stores,
        admin,
        vec![
            versions::service(&svc, &calls()),
            versions::instance(&inst),
            versions::endpoint(&b),
            versions::script(&endpoint_script(Scope::Space, "via-b", "b")),
            versions::endpoint(&a),
        ],
    )
    .await
}

impl World {
    /// A user holding exactly `perms`, and a token of theirs reaching every endpoint.
    pub async fn user_token(&self, perms: &[&str]) -> Result<(Uuid, String)> {
        self.restricted_token(perms, &[]).await
    }

    /// A user holding exactly `perms`, and a token of theirs restricted to `endpoints` (none:
    /// every endpoint).
    pub async fn restricted_token(
        &self,
        perms: &[&str],
        endpoints: &[&str],
    ) -> Result<(Uuid, String)> {
        let user = self
            .stores
            .user()
            .create(NewUser {
                email: format!("{}@example.com", Uuid::new_v4()),
                password: switchyard::secret::Secret::for_tests("correct horse battery staple"),
                perms: perms.iter().map(|p| (*p).to_owned()).collect(),
            })
            .await?;
        let minted = self
            .stores
            .service_token()
            .mint(
                user.id,
                "t".to_owned(),
                None,
                endpoints.iter().map(|e| slug(e)).collect(),
                false,
            )
            .await?;
        Ok((user.id, minted.plaintext))
    }

    /// A session cookie for a fresh user holding exactly `perms`.
    pub async fn cookie(&self, perms: &[&str]) -> Result<(Uuid, String)> {
        let id = self.db.create_user_with(perms).await?;
        Ok((id, self.db.session_cookie(id).await?))
    }

    /// A space token for `endpoints`, issued by the admin.
    pub async fn space_token(&self, endpoints: &[&str]) -> Result<(Uuid, String)> {
        let minted = self
            .stores
            .service_token()
            .mint_space(
                Some(self.admin_id),
                "space".to_owned(),
                chrono::Utc::now() + chrono::Duration::days(1),
                endpoints.iter().map(|e| slug(e)).collect(),
            )
            .await?;
        Ok((minted.record.id, minted.plaintext))
    }

    /// The runs of `endpoint`, newest first, as stored.
    pub async fn runs_of(&self, endpoint: &str) -> Result<Vec<switchyard::store::RunSummary>> {
        Ok(self
            .stores
            .run()
            .list_for_endpoint(&switchyard::store::RunVisibility::All, &slug(endpoint), 50)
            .await?)
    }
}

/// The text of an MCP `tools/call` result, parsed as JSON when it is.
pub fn tool_value(response: &Value) -> Value {
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_owned()))
}
