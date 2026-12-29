//! A space for the Fáze 3 trigger tests (`tests/hooks_intake.rs`, `tests/hooks_dispatch.rs`,
//! `tests/schedules.rs`, `tests/trigger_check.rs`): the 2d world (`nested_support`: service `svc`
//! with `get-item` / `put-item` / `slow-item`, instance `svc-inst`, endpoints `a` and `b`) plus
//! endpoint `w` (write ceiling, `svc-inst`) and space scripts a trigger can start:
//!
//! - `echo` — returns `event()`;
//! - `read-fail` — a read call, then a failing one (retried);
//! - `write-fail` — a write call, then a failing one (never retried);
//! - `child-write-fail` — a write through `endpoint("w", …)`, then a failing call;
//! - `slow` — one call to the slow upstream (1.5 s);
//! - `needs-n` — takes a required integer `n` and returns it.

use std::collections::BTreeSet;
use std::ops::Deref;

use anyhow::Result;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use switchyard::model::{
    Access, Budgets, EndpointItem, Param, ParamLocation, ParamType, Scope, ScriptDef,
};

use crate::common::versions;
use crate::nested_support::{self, World, endpoint, slug};

pub const SECRET: &str = "s3cret";

pub struct TWorld(pub World);

impl Deref for TWorld {
    type Target = World;
    fn deref(&self) -> &World {
        &self.0
    }
}

pub fn script(
    scope: Scope,
    name: &str,
    source: &str,
    instances: &[&str],
    endpoints: &[&str],
) -> ScriptDef {
    ScriptDef {
        access: switchyard::model::Access::Write,
        output_schema: serde_json::json!({}),
        scope,
        slug: slug(name),
        source: source.to_owned(),
        params: Vec::new(),
        instances: instances.iter().map(|s| slug(s)).collect::<BTreeSet<_>>(),
        endpoints: endpoints.iter().map(|s| slug(s)).collect::<BTreeSet<_>>(),
        commands: BTreeSet::new(),
        agents: Default::default(),
        budgets: Budgets::default(),
        description: None,
    }
}

pub async fn world() -> Result<TWorld> {
    let w = nested_support::world(&[]).await?;
    let mut wep = endpoint(
        Scope::Space,
        "w",
        vec![EndpointItem::Instance(slug("svc-inst"))],
    );
    wep.write_ceiling = Access::Write;
    let mut needs_n = script(Scope::Space, "needs-n", "n", &[], &[]);
    needs_n.params = vec![Param {
        name: "n".into(),
        location: ParamLocation::Local,
        ty: ParamType::Integer,
        required: true,
        default: None,
        fixed: None,
        enum_values: None,
        description: None,
        position: 0,
    }];
    let space = Scope::Space;
    // Only reads: an endpoint with a `read` ceiling may list it (issue #52).
    let mut echo = script(space, "echo", "event()", &[], &[]);
    echo.access = Access::Read;
    versions::put(
        &w.stores,
        w.admin_id,
        vec![
            versions::endpoint(&wep),
            versions::script(&echo),
            versions::script(&script(
                space,
                "read-fail",
                r#"api("svc-inst", "get-item", #{ "id": "1" }).await?; api("svc-inst", "nope", #{}).await?; 1"#,
                &["svc-inst"],
                &[],
            )),
            versions::script(&script(
                space,
                "write-fail",
                r#"api("svc-inst", "put-item", #{}).await?; api("svc-inst", "nope", #{}).await?; 1"#,
                &["svc-inst"],
                &[],
            )),
            versions::script(&script(
                space,
                "child-write-fail",
                r#"endpoint("w", "put-item", #{}).await?; endpoint("w", "nope", #{}).await?; 1"#,
                &[],
                &["w"],
            )),
            versions::script(&script(
                space,
                "slow",
                r#"api("svc-inst", "slow-item", #{}).await?"#,
                &["svc-inst"],
                &[],
            )),
            versions::script(&needs_n),
        ],
    )
    .await?;
    Ok(TWorld(w))
}

/// A GitHub-style `hmac` document.
pub fn github() -> Value {
    json!({
        "preset": "hmac", "header": "X-Hub-Signature-256", "algorithm": "sha256",
        "encoding": "hex", "prefix": "sha256=", "delivery_header": "X-GitHub-Delivery",
        "type_header": "X-GitHub-Event", "headers": ["user-agent"]
    })
}

pub fn sign(body: &[u8]) -> String {
    format!(
        "sha256={}",
        switchyard::trigger::verify::sign_hex_sha256(SECRET.as_bytes(), body)
    )
}

impl TWorld {
    /// `POST /api/hooks` as `cookie`.
    pub async fn create_hook(&self, cookie: &str, body: Value) -> (StatusCode, Value) {
        self.json(Method::POST, "/api/hooks", None, Some(cookie), Some(body))
            .await
    }

    /// An enabled space hook `name` over `script` with the GitHub preset, as the admin.
    pub async fn space_hook(&self, name: &str, script: &str, extra: Value) -> Value {
        let mut body = json!({
            "slug": name, "scope": "space", "script": script, "verify": github(),
            "secret": SECRET, "enabled": true
        });
        if let (Some(b), Some(e)) = (body.as_object_mut(), extra.as_object()) {
            for (k, v) in e {
                b.insert(k.clone(), v.clone());
            }
        }
        let (status, view) = self.create_hook(&self.admin_cookie, body).await;
        assert_eq!(status, StatusCode::CREATED, "{view:?}");
        view
    }

    /// A raw delivery to `/hooks/{slug}`.
    pub async fn deliver(
        &self,
        slug: &str,
        headers: &[(&str, &str)],
        content_type: Option<&str>,
        body: Vec<u8>,
    ) -> (StatusCode, Value, axum::http::HeaderMap) {
        let mut b = Request::builder()
            .method(Method::POST)
            .uri(format!("/hooks/{slug}"));
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        if let Some(ct) = content_type {
            b = b.header("content-type", ct);
        }
        let response = self
            .router
            .clone()
            .oneshot(b.body(Body::from(body)).expect("request"))
            .await
            .expect("router");
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            headers,
        )
    }

    /// A raw delivery whose response body is read as text.
    pub async fn deliver_text(
        &self,
        slug: &str,
        headers: &[(&str, &str)],
        content_type: Option<&str>,
        body: Vec<u8>,
    ) -> (StatusCode, String) {
        let mut b = Request::builder()
            .method(Method::POST)
            .uri(format!("/hooks/{slug}"));
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        if let Some(ct) = content_type {
            b = b.header("content-type", ct);
        }
        let response = self
            .router
            .clone()
            .oneshot(b.body(Body::from(body)).expect("request"))
            .await
            .expect("router");
        let status = response.status();
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    /// A signed GitHub-style JSON delivery with delivery id `id`.
    pub async fn deliver_signed(&self, hook: &str, id: &str, body: Value) -> (StatusCode, Value) {
        let bytes = serde_json::to_vec(&body).expect("json");
        let sig = sign(&bytes);
        let (status, value, _) = self
            .deliver(
                hook,
                &[
                    ("x-hub-signature-256", &sig),
                    ("x-github-delivery", id),
                    ("x-github-event", "push"),
                    ("user-agent", "GitHub-Hookshot/1"),
                    ("cookie", "should-not-be-kept"),
                ],
                Some("application/json"),
                bytes,
            )
            .await;
        (status, value)
    }

    /// The hook's deliveries as stored.
    pub async fn deliveries(&self, hook: &str) -> Vec<switchyard::store::DeliveryRecord> {
        let h = self
            .stores
            .hook()
            .get(&slug(hook))
            .await
            .expect("hook")
            .expect("hook exists");
        self.stores
            .delivery()
            .list(h.id, 100)
            .await
            .expect("deliveries")
    }

    /// Makes every pending delivery due now (skips the retry backoff).
    pub async fn make_due(&self) {
        use sea_orm::ConnectionTrait;
        self.db
            .conn
            .execute_unprepared(
                "UPDATE hook_deliveries SET next_attempt_at = now() WHERE status = 'pending'",
            )
            .await
            .expect("update");
    }

    pub async fn run(&self, id: Uuid) -> switchyard::store::RunDetail {
        self.stores
            .run()
            .get(&switchyard::store::RunVisibility::All, id)
            .await
            .expect("run")
            .expect("run exists")
            .0
    }
}
