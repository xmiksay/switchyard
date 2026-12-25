//! Fáze 3 "Hotovo": a valid and an invalid signature for each preset, replayed and duplicate
//! deliveries, the payload limit (`POST /hooks/{slug}`).

mod common;
mod fixture;
mod nested_support;
mod trigger_support;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::json;

use trigger_support::{SECRET, TWorld, github, sign, world};

async fn setup() -> Result<Option<TWorld>> {
    let Some(w) = world().await? else {
        return Ok(None);
    };
    w.space_hook("gh", "echo", json!({})).await;
    Ok(Some(w))
}

#[tokio::test]
async fn hmac_signature_valid_invalid_and_missing() -> Result<()> {
    let Some(w) = setup().await? else {
        return Ok(());
    };
    let (status, body) = w.deliver_signed("gh", "d-1", json!({"a": 1})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body:?}");
    assert_eq!(body["status"], "accepted");

    let bytes = br#"{"a":2}"#.to_vec();
    let wrong = sign(br#"{"a":3}"#);
    let (status, body, _) = w
        .deliver(
            "gh",
            &[
                ("x-hub-signature-256", &wrong),
                ("x-github-delivery", "d-2"),
            ],
            Some("application/json"),
            bytes.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({"error": "invalid_signature"}));
    let (status, _, _) = w
        .deliver(
            "gh",
            &[("x-github-delivery", "d-3")],
            Some("application/json"),
            bytes,
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // Only the valid one was stored.
    assert_eq!(w.deliveries("gh").await.len(), 1);
    Ok(())
}

#[tokio::test]
async fn hmac_with_a_signed_timestamp_takes_only_a_fresh_one() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    let verify = json!({
        "preset": "hmac", "header": "x-sig", "algorithm": "sha256", "encoding": "hex",
        "prefix": "v0=",
        "timestamp": {"header": "x-ts", "window_secs": 300, "signed": "v0:{timestamp}:{body}"}
    });
    w.space_hook("slackish", "echo", json!({"verify": verify}))
        .await;
    let body = b"payload=1".to_vec();
    let at = |offset: i64| (chrono::Utc::now().timestamp() + offset).to_string();
    for (offset, expect) in [
        (0, StatusCode::ACCEPTED),
        // Well past the 300 s window, so a second ticking over mid-test cannot matter.
        (-360, StatusCode::UNAUTHORIZED),
        (360, StatusCode::UNAUTHORIZED),
    ] {
        let ts = at(offset);
        let mut signed = format!("v0:{ts}:").into_bytes();
        signed.extend_from_slice(&body);
        let sig = format!(
            "v0={}",
            switchyard::trigger::verify::sign_hex_sha256(SECRET.as_bytes(), &signed)
        );
        let (status, value, _) = w
            .deliver(
                "slackish",
                &[("x-sig", &sig), ("x-ts", &ts)],
                Some("application/x-www-form-urlencoded"),
                body.clone(),
            )
            .await;
        assert_eq!(status, expect, "offset {offset}: {value:?}");
    }
    Ok(())
}

#[tokio::test]
async fn token_preset_only_in_its_header() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    let verify = json!({"preset": "token", "header": "X-Gitlab-Token"});
    w.space_hook("gl", "echo", json!({"verify": verify})).await;
    let (status, _, _) = w
        .deliver("gl", &[("x-gitlab-token", SECRET)], None, b"one".to_vec())
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let (status, _, _) = w
        .deliver("gl", &[("x-gitlab-token", "s3cre")], None, b"two".to_vec())
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, _) = w
        .deliver(&format!("gl?token={SECRET}"), &[], None, b"three".to_vec())
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    Ok(())
}

#[tokio::test]
async fn duplicates_by_id_and_by_body() -> Result<()> {
    let Some(w) = setup().await? else {
        return Ok(());
    };
    let (first, _) = w.deliver_signed("gh", "same", json!({"n": 1})).await;
    let (again, body) = w.deliver_signed("gh", "same", json!({"n": 2})).await;
    assert_eq!(first, StatusCode::ACCEPTED);
    assert_eq!(again, StatusCode::OK);
    assert_eq!(body, json!({"status": "duplicate", "delivery_id": "same"}));

    // Without a delivery header the body hash is the id: same body, same delivery.
    let bytes = br#"{"x":1}"#.to_vec();
    let sig = sign(&bytes);
    let headers = [("x-hub-signature-256", sig.as_str())];
    let (a, _, _) = w
        .deliver("gh", &headers, Some("application/json"), bytes.clone())
        .await;
    let (b, _, _) = w
        .deliver("gh", &headers, Some("application/json"), bytes)
        .await;
    assert_eq!((a, b), (StatusCode::ACCEPTED, StatusCode::OK));
    let other = br#"{"x":2}"#.to_vec();
    let sig = sign(&other);
    let (c, _, _) = w
        .deliver(
            "gh",
            &[("x-hub-signature-256", &sig)],
            Some("application/json"),
            other,
        )
        .await;
    assert_eq!(c, StatusCode::ACCEPTED);
    assert_eq!(w.deliveries("gh").await.len(), 3);

    // One run per delivery, however often it was sent.
    assert_eq!(
        switchyard::server::triggers::dispatcher::drain(&w.state).await,
        3
    );
    Ok(())
}

#[tokio::test]
async fn payload_limits_and_backpressure() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    w.space_hook(
        "small",
        "echo",
        json!({"limits": {"max_payload_bytes": 16, "max_pending": 1}}),
    )
    .await;
    let big = vec![b'a'; 17];
    let sig = sign(&big);
    let (status, _, _) = w
        .deliver("small", &[("x-hub-signature-256", &sig)], None, big)
        .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    let bad = vec![0xff, 0xfe];
    let sig = sign(&bad);
    let (status, _, _) = w
        .deliver("small", &[("x-hub-signature-256", &sig)], None, bad)
        .await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert!(w.deliveries("small").await.is_empty());

    let one = b"one".to_vec();
    let sig = sign(&one);
    let (status, _, _) = w
        .deliver("small", &[("x-hub-signature-256", &sig)], None, one)
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let two = b"two".to_vec();
    let sig = sign(&two);
    let (status, _, headers) = w
        .deliver("small", &[("x-hub-signature-256", &sig)], None, two)
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(headers["retry-after"], "60");
    // A re-send of what is already stored is a duplicate even with the queue full.
    let one = b"one".to_vec();
    let sig = sign(&one);
    let (status, body, _) = w
        .deliver("small", &[("x-hub-signature-256", &sig)], None, one)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "duplicate");
    assert_eq!(w.deliveries("small").await.len(), 1);
    Ok(())
}

#[tokio::test]
async fn unknown_disabled_and_blocked_hooks_are_not_found() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    let (status, body, _) = w.deliver("nope", &[], None, b"x".to_vec()).await;
    assert_eq!(
        (status, body),
        (StatusCode::NOT_FOUND, json!({"error": "not_found"}))
    );

    let (status, _) = w
        .create_hook(
            &w.admin_cookie,
            json!({"slug": "off", "scope": "space", "script": "echo", "verify": github()}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _, _) = w.deliver("off", &[], None, b"x".to_vec()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A personal hook whose owner was disabled.
    let (owner, cookie) = w.cookie(&["member"]).await?;
    let mine = trigger_support::script(
        switchyard::model::Scope::User(owner),
        "mine",
        "event()",
        &[],
        &[],
    );
    w.stores.script().create(&mine, &Default::default()).await?;
    let (status, view) = w
        .create_hook(
            &cookie,
            json!({"slug": "own", "script": "mine", "verify": github(), "secret": SECRET,
                   "enabled": true}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{view:?}");
    assert!(view.get("secret").is_none());
    assert_eq!(view["has_secret"], true);
    let (status, _) = w.deliver_signed("own", "p-1", json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    w.stores.user().set_disabled(owner, true).await?;
    let (status, _) = w.deliver_signed("own", "p-2", json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, list) = w
        .json(Method::GET, "/api/hooks", None, Some(&w.admin_cookie), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(!list.to_string().contains(SECRET));
    Ok(())
}

/// Creating and changing a hook are one transaction each: a failing later step leaves no
/// disabled hook holding the slug, and no new secret without the rest of the change.
#[tokio::test]
async fn a_failed_hook_write_leaves_nothing_behind() -> Result<()> {
    use sea_orm::ConnectionTrait;
    let Some(w) = world().await? else {
        return Ok(());
    };
    w.db.conn
        .execute_unprepared(
            "CREATE FUNCTION refuse_hook() RETURNS trigger LANGUAGE plpgsql AS \
             $$ BEGIN RAISE EXCEPTION 'injected'; END $$; \
             CREATE TRIGGER refuse_hook BEFORE UPDATE ON hooks FOR EACH ROW \
             WHEN (NEW.enabled OR NEW.description = 'boom') EXECUTE FUNCTION refuse_hook();",
        )
        .await?;
    let body = json!({"slug": "tx", "scope": "space", "script": "echo", "verify": github(),
                      "secret": SECRET, "enabled": true});
    let (status, _) = w.create_hook(&w.admin_cookie, body.clone()).await;
    assert!(status.is_server_error(), "{status}");
    let (status, _) = w
        .json(
            Method::GET,
            "/api/hooks/tx",
            None,
            Some(&w.admin_cookie),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let disabled = json!({"slug": "tx", "scope": "space", "script": "echo", "verify": github()});
    let (status, view) = w.create_hook(&w.admin_cookie, disabled).await;
    assert_eq!(status, StatusCode::CREATED, "{view:?}");
    let change = json!({"script": "echo", "verify": github(), "secret": SECRET,
                        "description": "boom"});
    let (status, _) = w
        .json(
            Method::PUT,
            "/api/hooks/tx",
            None,
            Some(&w.admin_cookie),
            Some(change),
        )
        .await;
    assert!(status.is_server_error(), "{status}");
    let (_, view) = w
        .json(
            Method::GET,
            "/api/hooks/tx",
            None,
            Some(&w.admin_cookie),
            None,
        )
        .await;
    assert_eq!(view["has_secret"], false, "{view:?}");
    Ok(())
}
