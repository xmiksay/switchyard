//! The Errors section's follow-ups (#88): a trigger's `review` claim lists that trigger's
//! failures, a personal write leaves the space's cached broken state alone, and a definition
//! that breaks a pack rule is listed under its object — never a space one a personal instance
//! borrows, and beside a plan failure, each row with the object's tags —, a store failure is
//! `check_failed`, generation bumps never lose one, and a runner's repeated refusal keeps its
//! first time.

use std::collections::BTreeSet;
use std::time::Duration;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use sea_orm::ConnectionTrait;
use serde_json::json;

use crate::api_support::{self, setup};
use crate::errors_events::triggers;
use crate::errors_state::{get, names, set};

#[tokio::test]
async fn a_trigger_reviewer_sees_that_triggers_failures() -> Result<()> {
    let h = setup().await?;
    triggers(&h).await?;
    let (_, member) = h.cookie_for(&["member"]).await?;
    let (_, hooks) = h.cookie_for(&["member", "hook.the-hook.review"]).await?;
    let (_, schedules) = h
        .cookie_for(&["member", "schedule.the-schedule.review"])
        .await?;
    let (_, other) = h
        .cookie_for(&["member", "hook.another.review", "schedule.the-hook.review"])
        .await?;
    for (cookie, expected) in [
        (&member, &[][..]),
        (&hooks, &["delivery:the-hook"]),
        (&schedules, &["firing:the-schedule"]),
        (&other, &[]),
        (
            &h.admin_cookie,
            &["delivery:the-hook", "firing:the-schedule"],
        ),
    ] {
        let page = get(&h, cookie, "/api/errors/events").await;
        assert_eq!(names(&page), set(expected), "{page:#}");
        let count = get(&h, cookie, "/api/errors/count").await;
        assert_eq!(count["events"], page["total"], "{count:#}");
        assert_eq!(
            count["kinds"]["hook"]["events"],
            json!(usize::from(expected.contains(&"delivery:the-hook"))),
            "{count:#}"
        );
    }
    // Triggers are space-only: a personal filter keeps none.
    let page = get(&h, &hooks, "/api/errors/events?scope=personal").await;
    assert_eq!(page["total"], json!(0), "{page:#}");
    h.db.teardown().await
}

#[tokio::test]
async fn a_personal_write_moves_only_the_personal_generation() -> Result<()> {
    let h = setup().await?;
    let (_, alice) = h.cookie_for(&["member"]).await?;
    let meta = h.stores.meta();
    let (space, all) = (
        meta.space_generation().await?,
        meta.definitions_generation().await?,
    );
    let script = json!({"slug": "a-script", "output_schema": {}, "source": "1",
        "instances": [], "access": "read"});
    let (status, body) =
        api_support::with_cookie(&h, &alice, Method::POST, "/api/scripts", Some(script)).await;
    assert_eq!(status, StatusCode::CREATED, "{body:?}");
    assert_eq!(meta.space_generation().await?, space, "a personal write");
    assert!(meta.definitions_generation().await? > all);

    // A space write (approved) moves both.
    let service = json!({
        "slug": "svc", "scope": "space", "base_url": "https://svc.example.com/",
        "origin_allowlist": ["https://svc.example.com"],
        "timeout_ms": 5000, "max_concurrency": 4, "max_response_bytes": 1_000_000
    });
    let (status, body) = api_support::admin(&h, Method::POST, "/api/services", Some(service)).await;
    assert_eq!(status, StatusCode::CREATED, "{body:?}");
    assert_eq!(
        meta.space_generation().await?,
        space,
        "a draft moves nothing"
    );
    api_support::approve_all(&h).await;
    assert!(meta.space_generation().await? > space, "an approval");
    h.db.teardown().await
}

#[tokio::test]
async fn a_pack_rule_is_listed_under_its_object() -> Result<()> {
    let h = setup().await?;
    let (_, alice) = h.cookie_for(&["member"]).await?;
    let service = json!({
        "slug": "a-svc", "base_url": "https://a-svc.example.com/",
        "origin_allowlist": ["https://a-svc.example.com"],
        "timeout_ms": 5000, "max_concurrency": 4, "max_response_bytes": 1_000_000
    });
    let (status, body) =
        api_support::with_cookie(&h, &alice, Method::POST, "/api/services", Some(service)).await;
    assert_eq!(status, StatusCode::CREATED, "{body:?}");
    let page = get(&h, &alice, "/api/errors/state").await;
    assert_eq!(page["total"], json!(0), "{page:#}");

    // A credential in a header, behind every check's back: what a save would refuse.
    h.db.conn
        .execute_unprepared(
            "UPDATE services SET default_headers = '{\"X-Key\": \"ghp_0123456789abcdefghij\"}' \
             WHERE slug = 'a-svc'",
        )
        .await?;
    h.stores.meta().bump_definitions_generation().await?;
    let page = get(&h, &alice, "/api/errors/state").await;
    assert_eq!(names(&page), set(&["service:a-svc"]), "{page:#}");
    let item = &page["items"][0];
    assert_eq!(item["code"], json!("pack_rule"), "{item:#}");
    assert_eq!(item["scope"], json!("personal"), "{item:#}");
    let message = item["message"].as_str().unwrap_or_default();
    assert!(message.contains("credential"), "{item:#}");
    assert!(!message.contains("ghp_"), "never the value: {item:#}");
    let count = get(&h, &alice, "/api/errors/count").await;
    assert_eq!(count["kinds"]["service"]["state"], json!(1), "{count:#}");
    h.db.teardown().await
}

/// `kind:name:code` of every item of a page, repeats kept.
fn coded(page: &serde_json::Value) -> Vec<String> {
    let mut out: Vec<String> = page["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|i| {
            let s = |k: &str| i[k].as_str().unwrap_or_default().to_owned();
            format!("{}:{}:{}", s("kind"), s("name"), s("code"))
        })
        .collect();
    out.sort();
    out
}

fn service(slug: &str, scope: &str) -> serde_json::Value {
    json!({
        "slug": slug, "scope": scope, "base_url": format!("https://{slug}.example.com/"),
        "origin_allowlist": [format!("https://{slug}.example.com")],
        "timeout_ms": 5000, "max_concurrency": 4, "max_response_bytes": 1_000_000
    })
}

async fn created(h: &api_support::Harness, cookie: &str, path: &str, body: serde_json::Value) {
    let (status, out) = api_support::with_cookie(h, cookie, Method::POST, path, Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{path}: {out:?}");
}

/// A credential in `slug`'s header, behind every check's back: what a save would refuse.
async fn leak_a_credential(h: &api_support::Harness, slug: &str) -> Result<()> {
    h.db.conn
        .execute_unprepared(&format!(
            "UPDATE services SET default_headers = '{{\"X-Key\": \"ghp_0123456789abcdefghij\"}}' \
             WHERE slug = '{slug}'"
        ))
        .await?;
    h.stores.meta().bump_definitions_generation().await?;
    Ok(())
}

/// A space service a personal instance runs over joins that scope's snapshot, but its pack-rule
/// problem is the space's: listed there, never as the user's.
#[tokio::test]
async fn a_borrowed_space_service_is_never_a_personal_problem() -> Result<()> {
    let h = setup().await?;
    let (_, alice) = h.cookie_for(&["member"]).await?;
    let (status, body) = api_support::admin(
        &h,
        Method::POST,
        "/api/services",
        Some(service("s-svc", "space")),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body:?}");
    api_support::approve_all(&h).await;
    let inst = json!({"slug": "a-inst", "service": "s-svc"});
    created(&h, &alice, "/api/instances", inst).await;
    leak_a_credential(&h, "s-svc").await?;

    let page = get(&h, &alice, "/api/errors/state").await;
    assert_eq!(page["total"], json!(0), "{page:#}");
    let page = get(&h, &h.admin_cookie, "/api/errors/state").await;
    assert_eq!(coded(&page), ["service:s-svc:pack_rule"], "{page:#}");
    h.db.teardown().await
}

/// An endpoint that fails to plan keeps its pack-rule item: both are listed.
#[tokio::test]
async fn a_plan_failure_does_not_hide_a_pack_rule() -> Result<()> {
    let h = setup().await?;
    let (_, alice) = h.cookie_for(&["member"]).await?;
    let script = json!({"slug": "a-script", "output_schema": {}, "source": "1",
        "instances": [], "access": "read"});
    created(&h, &alice, "/api/scripts", script).await;
    let endpoint = json!({"slug": "a-ep", "items": [{"script": "a-script"}]});
    created(&h, &alice, "/api/endpoints", endpoint).await;
    // What m0018 did to a script: above the endpoint's read ceiling.
    h.db.conn
        .execute_unprepared("UPDATE scripts SET access = 'write' WHERE slug = 'a-script'")
        .await?;
    h.stores.meta().bump_definitions_generation().await?;
    let page = get(&h, &alice, "/api/errors/state").await;
    assert_eq!(
        coded(&page),
        ["endpoint:a-ep:pack_rule", "endpoint:a-ep:plan_failed"],
        "{page:#}"
    );
    let count = get(&h, &alice, "/api/errors/count").await;
    assert_eq!(count["kinds"]["endpoint"]["state"], json!(2), "{count:#}");

    // Both rows of the one endpoint carry its tags.
    let tag = Some(json!({"slug": "ops"}));
    let (status, body) = api_support::admin(&h, Method::POST, "/api/tags", tag).await;
    assert_eq!(status, StatusCode::CREATED, "{body:?}");
    let assign = Some(json!({"tags": ["ops"]}));
    let path = "/api/object_tags/endpoint/a-ep";
    let (status, body) = api_support::with_cookie(&h, &alice, Method::PUT, path, assign).await;
    assert!(status.is_success(), "{status} {body:?}");
    let page = get(&h, &alice, "/api/errors/state").await;
    let tags: Vec<_> = page["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|i| &i["tags"])
        .collect();
    assert_eq!(tags, [&json!(["ops"]), &json!(["ops"])], "{page:#}");
    h.db.teardown().await
}

/// A store failure while planning one definition lists it `check_failed` and the rest as ever.
#[tokio::test]
async fn a_store_failure_lists_the_object_as_check_failed() -> Result<()> {
    let h = setup().await?;
    let (_, alice) = h.cookie_for(&["member"]).await?;
    created(&h, &alice, "/api/services", service("c-svc", "personal")).await;
    created(&h, &alice, "/api/services", service("d-svc", "personal")).await;
    let inst = json!({"slug": "c-inst", "service": "c-svc"});
    created(&h, &alice, "/api/instances", inst).await;
    let endpoint = json!({"slug": "c-ep", "items": [{"instance": "c-inst"}]});
    created(&h, &alice, "/api/endpoints", endpoint).await;
    // A base_url with an opaque origin reads fine but cannot be planned: `ResolveError::Store`.
    h.db.conn
        .execute_unprepared(
            "UPDATE services SET base_url = 'data:text/plain,x' WHERE slug = 'c-svc'",
        )
        .await?;
    leak_a_credential(&h, "d-svc").await?;

    let page = get(&h, &alice, "/api/errors/state").await;
    let found = coded(&page);
    assert!(
        found.contains(&"endpoint:c-ep:check_failed".to_owned()),
        "{page:#}"
    );
    assert!(
        found.contains(&"service:d-svc:pack_rule".to_owned()),
        "{page:#}"
    );
    let item = page["items"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|i| i["code"] == json!("check_failed"))
        .cloned()
        .unwrap_or_default();
    let message = item["message"].as_str().unwrap_or_default();
    assert!(
        !message.contains("data:"),
        "never the store's error: {item:#}"
    );
    h.db.teardown().await
}

/// Concurrent bumps each count: one statement, not a read and a write.
#[tokio::test]
async fn concurrent_generation_bumps_all_count() -> Result<()> {
    let h = setup().await?;
    let meta = h.stores.meta();
    let (space, all) = (
        meta.space_generation().await?,
        meta.definitions_generation().await?,
    );
    let bumps = (0..16).map(|_| {
        let meta = meta.clone();
        tokio::spawn(async move { meta.bump_definitions_generation().await })
    });
    for bump in futures::future::join_all(bumps).await {
        bump??;
    }
    assert_eq!(meta.space_generation().await?, space + 16);
    assert_eq!(meta.definitions_generation().await?, all + 16);
    h.db.teardown().await
}

/// A runner refused again at the same protocol keeps its first refusal's time (no write per
/// reconnect); a refusal at another protocol replaces it.
#[tokio::test]
async fn a_repeated_refusal_keeps_its_first_time() -> Result<()> {
    let h = setup().await?;
    let runner = h.stores.runner();
    let labels = BTreeSet::new();
    let ttl = Duration::from_secs(3600);
    let (old, _) = runner
        .create("old", switchyard::model::Scope::Space, &labels, None, ttl)
        .await?;
    let refused = || async {
        let row = runner.get(old.id).await?.context("the runner")?;
        row.refused.context("a refusal")
    };
    runner.refused_hello(old.id, 3).await?;
    let first = refused().await?;
    tokio::time::sleep(Duration::from_millis(20)).await;
    runner.refused_hello(old.id, 3).await?;
    let again = refused().await?;
    assert_eq!((again.protocol, again.at), (3, first.at));
    tokio::time::sleep(Duration::from_millis(20)).await;
    runner.refused_hello(old.id, 2).await?;
    let other = refused().await?;
    assert_eq!(other.protocol, 2);
    assert!(other.at > first.at, "{other:?} after {first:?}");
    h.db.teardown().await
}
