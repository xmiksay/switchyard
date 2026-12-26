//! `runner.image` on commands and agents (roadmap Fáze 9, Rozhodnutí 9): it round-trips through
//! the API and the store (absent when unset); a personal definition, one with labels beside it
//! or a malformed reference is refused (`400`, like every definition check); and a job with an
//! image never reaches a daemon — with no k8s pool configured it fails `k8s_disabled` at once.

use crate::agent_support;
use crate::command_support;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use switchyard::model::Scope;

use crate::common::versions;
use crate::nested_support::slug;

fn body(name: &str, scope: &str, runner: Value) -> Value {
    json!({
        "slug": name, "scope": scope,
        "script": ["echo hi"],
        "runner": runner,
        "max_duration_ms": 5000, "queue_ttl_ms": 5000, "output_schema": {}
    })
}

#[tokio::test]
async fn an_image_round_trips_and_is_refused_where_k8s_cannot_run_it() -> Result<()> {
    let w = command_support::world().await?;
    let cookie = w.admin_cookie.clone();
    let post = |b: Value| {
        let cookie = cookie.clone();
        let w = &w;
        async move {
            w.json(Method::POST, "/api/commands", None, Some(&cookie), Some(b))
                .await
        }
    };
    let (status, created) = post(body(
        "boxed",
        "space",
        json!({"labels": [], "image": "busybox:1.36"}),
    ))
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created:?}");
    versions::approve_all(&w.stores, w.admin_id).await?;
    let def = w
        .stores
        .command()
        .get(Scope::Space, &slug("boxed"))
        .await?
        .context("approved")?;
    assert_eq!(def.runner.image.as_deref(), Some("busybox:1.36"));
    let (_, shown) = w
        .json(
            Method::GET,
            "/api/commands/boxed",
            None,
            Some(&cookie),
            None,
        )
        .await;
    assert_eq!(shown["runner"]["image"], json!("busybox:1.36"), "{shown:?}");
    // No image: the key is not there at all (the version hash of older definitions holds).
    let (_, plain) = w
        .json(Method::GET, "/api/commands/fail", None, Some(&cookie), None)
        .await;
    assert_eq!(plain["runner"], json!({"labels": ["test"]}), "{plain:?}");

    for (name, scope, runner, why) in [
        (
            "mine",
            "personal",
            json!({"labels": [], "image": "busybox"}),
            "k8s pool only",
        ),
        (
            "both",
            "space",
            json!({"labels": ["test"], "image": "busybox"}),
            "must be empty",
        ),
        (
            "garbage",
            "space",
            json!({"labels": [], "image": "Not An Image"}),
            "image reference",
        ),
    ] {
        let (status, refused) = post(body(name, scope, runner)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name}: {refused:?}");
        assert!(refused.to_string().contains(why), "{name}: {refused:?}");
    }
    w.db.teardown().await
}

#[tokio::test]
async fn a_personal_agent_with_an_image_is_refused() -> Result<()> {
    let w = agent_support::world().await?;
    let (_, cookie) = w.cookie(&["member"]).await?;
    let mut spec = serde_json::to_value(agent_support::reviewer())?;
    spec["runner"] = json!({"labels": [], "image": "node:22-slim"});
    spec["endpoints"] = json!([]);
    spec["skills"] = json!([]);
    spec["allowed_tools"] = json!(["Read"]);
    let mut b = spec.clone();
    b["slug"] = json!("my-agent");
    b["scope"] = json!("personal");
    let (status, refused) = w
        .json(Method::POST, "/api/agents", None, Some(&cookie), Some(b))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused:?}");
    assert!(refused.to_string().contains("k8s pool only"), "{refused:?}");
    w.db.teardown().await
}

#[tokio::test]
async fn an_image_job_never_reaches_a_daemon_and_fails_while_k8s_is_off() -> Result<()> {
    // The world's daemon `test-runner` is online; a selector with no labels would fit it.
    let w = command_support::world().await?;
    let mut boxed = command_support::command("boxed", &["echo hi"], Vec::new());
    boxed.runner.labels.clear();
    boxed.runner.image = Some("busybox:1.36".into());
    versions::put(&w.stores, w.admin_id, vec![versions::command(&boxed)]).await?;
    let (status, body) = command_support::test_run(&w, &w.admin_cookie, "boxed", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert_eq!(body["status"], json!("failed"), "{body:?}");
    assert_eq!(
        body["exec"]["error_kind"],
        json!("k8s_disabled"),
        "{body:?}"
    );
    assert!(
        body["exec"]["runner"].is_null(),
        "no runner took it: {body:?}"
    );
    w.db.teardown().await
}
