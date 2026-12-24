//! Shared world for the draft-run tests (roadmap 2c).
#![allow(dead_code)]

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use crate::delegation_support::{D, call, created};
use crate::flow::login_as;

/// crm (approved) behind an app instance `crm-app-inst` on `ep-app` and a delegated instance
/// `crm-obo` on `ep-obo`, all approved by the admin Alice.
pub async fn world(d: &D) -> String {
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

pub async fn edit_service(d: &D, cookie: &str, timeout_ms: u32) {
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

pub fn probe(method: &str) -> Value {
    probe_on("crm-app-inst", method)
}

/// A script calling `method` of `instance`, returning the value or the error object.
pub fn probe_on(instance: &str, method: &str) -> Value {
    let source = format!(
        r#"match api("{instance}", "{method}", #{{}}).await {{ Ok(v) => v, Err(e) => e }}"#
    );
    json!({"source": source, "instances": [instance]})
}

/// `cookie` drafts script `probe` (calling `method` of `instance`) and endpoint `ep-draft`
/// listing it, in the space.
pub async fn draft_probe(d: &D, cookie: &str, instance: &str, method: &str) {
    let mut body = probe_on(instance, method);
    body["slug"] = json!("probe");
    body["scope"] = json!("space");
    created(&d.router, cookie, "/api/scripts", body).await;
    created(
        &d.router,
        cookie,
        "/api/endpoints",
        json!({"slug": "ep-draft", "scope": "space", "write_ceiling": "write",
               "items": [{"script": "probe"}]}),
    )
    .await;
}

pub async fn run_probe(d: &D, cookie: &str) -> (StatusCode, Value) {
    call(
        &d.router,
        cookie,
        Method::POST,
        "/api/scripts/probe/test",
        Some(json!({"args": {}, "endpoint": "ep-draft"})),
    )
    .await
}
