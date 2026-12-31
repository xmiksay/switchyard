//! The Errors section's follow-ups (#88): a trigger's `review` claim lists that trigger's
//! failures, a personal write leaves the space's cached broken state alone, and a definition
//! that breaks a pack rule is listed under its object.

use anyhow::Result;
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
