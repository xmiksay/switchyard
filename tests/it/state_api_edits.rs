//! `/api/state` edits and listing (issue #81): the key limit holds for a person as for a script,
//! the TTL can be set, kept and cleared, values are checked like a script's, the list takes the
//! #64 contract, and a human edit's new version beats a stale `state_cas` or `expected_version`.

use crate::api_support;
use crate::state_api::{draft_layer, entry};

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use serde_json::json;

use api_support::{admin, setup, setup_with};

#[tokio::test]
async fn the_key_limit_holds_for_a_human_set() -> Result<()> {
    let h = setup_with(&[("SY_STATE_MAX_KEYS", "2")]).await?;
    for key in ["a", "b"] {
        let (status, _) = admin(
            &h,
            Method::PUT,
            &entry("space", "ns", key),
            Some(json!({"value": 1})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }
    let (status, body) = admin(
        &h,
        Method::PUT,
        &entry("space", "ns", "c"),
        Some(json!({"value": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body.to_string().contains("SY_STATE_MAX_KEYS"), "{body:?}");
    // Rewriting a key it holds creates none; another partition counts its own.
    let (status, _) = admin(
        &h,
        Method::PUT,
        &entry("space", "ns", "a"),
        Some(json!({"value": 2})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = admin(
        &h,
        Method::PUT,
        &entry("personal", "ns", "c"),
        Some(json!({"value": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, parts) = admin(&h, Method::GET, "/api/state/partitions", None).await;
    assert_eq!(parts["max_keys"], 2);
    assert_eq!(parts["partitions"][0]["partition"], "space");
    assert_eq!(parts["partitions"][0]["keys"], 2);
    h.db.teardown().await
}

#[tokio::test]
async fn a_ttl_is_set_kept_and_cleared() -> Result<()> {
    let h = setup().await?;
    let at = entry("personal", "ns", "k");
    admin(
        &h,
        Method::PUT,
        &at,
        Some(json!({"value": 1, "ttl_ms": 3_600_000})),
    )
    .await;
    let (_, got) = admin(&h, Method::GET, &at, None).await;
    let expires = got["expires_at"].as_str().context("an expiry")?.to_owned();
    // A value rewritten without ttl_ms keeps its expiry (what is left of it).
    let (_, kept) = admin(&h, Method::PUT, &at, Some(json!({"value": 2}))).await;
    let kept_at = kept["expires_at"].as_str().context("kept")?;
    let drift = chrono::DateTime::parse_from_rfc3339(&expires)?
        - chrono::DateTime::parse_from_rfc3339(kept_at)?;
    assert!(drift.num_seconds().abs() <= 5, "{expires} vs {kept_at}");
    // `null` clears it, on a write or a re-time.
    let (_, cleared) = admin(
        &h,
        Method::PUT,
        &at,
        Some(json!({"value": 3, "ttl_ms": null})),
    )
    .await;
    assert_eq!(cleared["expires_at"], json!(null));
    let (_, retimed) = admin(&h, Method::PATCH, &at, Some(json!({"ttl_ms": 60_000}))).await;
    assert!(retimed["expires_at"].is_string(), "{retimed:?}");
    assert_eq!(retimed["value"], 3, "re-timing keeps the value");
    let (_, forever) = admin(&h, Method::PATCH, &at, Some(json!({"ttl_ms": null}))).await;
    assert_eq!(forever["expires_at"], json!(null));
    for bad in [json!({"ttl_ms": 0}), json!({"ttl_ms": -5})] {
        let (status, _) = admin(&h, Method::PATCH, &at, Some(bad)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let (status, _) = admin(
        &h,
        Method::PATCH,
        &entry("personal", "ns", "none"),
        Some(json!({"ttl_ms": 1000})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    h.db.teardown().await
}

#[tokio::test]
async fn writes_are_checked_like_a_scripts() -> Result<()> {
    let h = setup_with(&[("SY_STATE_MAX_VALUE_BYTES", "64")]).await?;
    let long = "x".repeat(300);
    for (path, body) in [
        (entry("space", "ns", "k"), json!({})),
        (entry("space", "ns", "k"), json!({"value": 1, "hash": "p"})),
        (entry("space", "ns", "k"), json!({"value": "y".repeat(100)})),
        (entry("space", &long, "k"), json!({"value": 1})),
        (entry("space", "ns", "k"), json!({"value": 1, "ttl_ms": 0})),
        (
            entry("space", "ns", "k"),
            json!({"value": 1, "expected_version": -1}),
        ),
    ] {
        let (status, resp) = admin(&h, Method::PUT, &path, Some(body.clone())).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}: {resp:?}");
    }
    // A re-time is checked alike.
    let (status, resp) = admin(
        &h,
        Method::PATCH,
        &entry("space", "ns", "k"),
        Some(json!({"ttl_ms": 1000, "expected_version": -1})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{resp:?}");
    // `null` is a value like any other; an unknown field is refused.
    let (status, null) = admin(
        &h,
        Method::PUT,
        &entry("space", "ns", "n"),
        Some(json!({"value": null})),
    )
    .await;
    assert_eq!((status, &null["value"]), (StatusCode::OK, &json!(null)));
    let (status, _) = admin(
        &h,
        Method::PUT,
        &entry("space", "ns", "n"),
        Some(json!({"value": 1, "mode": "x"})),
    )
    .await;
    assert!(status.is_client_error());
    h.db.teardown().await
}

#[tokio::test]
async fn the_list_takes_the_list_contract() -> Result<()> {
    let h = setup().await?;
    for (ns, key) in [
        ("orders", "a"),
        ("orders", "b"),
        ("users", "alice"),
        ("users", "bob"),
    ] {
        admin(
            &h,
            Method::PUT,
            &entry("space", ns, key),
            Some(json!({"value": 1})),
        )
        .await;
    }
    admin(
        &h,
        Method::PUT,
        &entry("space", "users", "pin"),
        Some(json!({"hash": "p"})),
    )
    .await;
    let keys = |v: &serde_json::Value| -> Vec<String> {
        v["items"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|i| {
                        format!(
                            "{}/{}",
                            i["namespace"].as_str().unwrap_or(""),
                            i["key"].as_str().unwrap_or("")
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let (_, all) = admin(&h, Method::GET, "/api/state", None).await;
    assert_eq!(all["total"], 5);
    assert_eq!(keys(&all)[0], "orders/a");
    let (_, users) = admin(
        &h,
        Method::GET,
        "/api/state?namespace=users&mode=value",
        None,
    )
    .await;
    assert_eq!(keys(&users), ["users/alice", "users/bob"]);
    let (_, q) = admin(&h, Method::GET, "/api/state?q=ALI", None).await;
    assert_eq!(keys(&q), ["users/alice"]);
    let (_, page) = admin(
        &h,
        Method::GET,
        "/api/state?sort=key&order=desc&limit=2&offset=1",
        None,
    )
    .await;
    assert_eq!(
        (page["total"].clone(), page["limit"].clone()),
        (json!(5), json!(2))
    );
    assert_eq!(keys(&page), ["users/bob", "orders/b"]);
    for bad in [
        "/api/state?partition=space&partition=personal",
        "/api/state?tag=x",
        "/api/state?mode=secret",
        "/api/state?sort=value",
    ] {
        let (status, _) = admin(&h, Method::GET, bad, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    }
    h.db.teardown().await
}

#[tokio::test]
async fn a_draft_layer_edits_its_own_copy_never_the_space() -> Result<()> {
    let h = setup().await?;
    let space = entry("space", "ns", "k");
    admin(&h, Method::PUT, &space, Some(json!({"value": 1}))).await;
    let layer = draft_layer(&h, &h.admin_cookie, "layered").await?;
    let draft = entry(&layer, "ns", "k");
    let (_, read) = admin(&h, Method::GET, &draft, None).await;
    assert_eq!(
        (read["value"].clone(), read["inherited"].clone()),
        (json!(1), json!(true))
    );
    // Re-timing a read-through entry copies it into the layer.
    let (status, own) = admin(&h, Method::PATCH, &draft, Some(json!({"ttl_ms": 60_000}))).await;
    assert_eq!(status, StatusCode::OK, "{own:?}");
    assert_eq!(
        (own["value"].clone(), own["inherited"].clone()),
        (json!(1), json!(false))
    );
    let (_, untouched) = admin(&h, Method::GET, &space, None).await;
    assert_eq!(untouched["expires_at"], json!(null));
    // Deleting hides it from the layer only.
    let (status, _) = admin(&h, Method::DELETE, &draft, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = admin(&h, Method::GET, &draft, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = admin(&h, Method::GET, &space, None).await;
    assert_eq!(status, StatusCode::OK);
    h.db.teardown().await
}

#[tokio::test]
async fn a_human_write_bumps_the_version_so_a_stale_cas_fails() -> Result<()> {
    let h = setup().await?;
    let state = h.stores.state();
    let scope = switchyard::model::Scope::Space;
    let write = |v| switchyard::model::StateWrite::Value(json!(v));
    let mut version = match state.set(scope, "ns", "k", write(1), None, 100).await? {
        switchyard::model::StateWriteOutcome::Written(v) => v,
        other => anyhow::bail!("{other:?}"),
    };
    let at = entry("space", "ns", "k");
    let edits = [
        (Method::PUT, Some(json!({"value": 2}))),
        (Method::PATCH, Some(json!({"ttl_ms": 60_000}))),
    ];
    for (method, body) in edits {
        let (status, after) = admin(&h, method.clone(), &at, body).await;
        assert_eq!(status, StatusCode::OK, "{after:?}");
        assert!(after["version"].as_i64().context("version")? > version);
        // What a script's `state_cas` calls, with the version it read before the human edit.
        let stale = state
            .cas(scope, "ns", "k", version, write(9), None, 100)
            .await?;
        assert_eq!(
            stale,
            switchyard::model::StateWriteOutcome::VersionMismatch,
            "{method}"
        );
        version = after["version"].as_i64().context("version")?;
    }
    // The UI's own compare-and-swap: a stale expected_version is a 409 and writes nothing.
    let (status, _) = admin(
        &h,
        Method::PUT,
        &at,
        Some(json!({"value": 5, "expected_version": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, ok) = admin(
        &h,
        Method::PUT,
        &at,
        Some(json!({"value": 5, "expected_version": version})),
    )
    .await;
    assert_eq!((status, &ok["value"]), (StatusCode::OK, &json!(5)));
    // A deletion leaves a script nothing to swap; a stale expected_version deletes nothing.
    let v = ok["version"].as_i64().context("version")?;
    for (stale, want) in [
        (v - 1, StatusCode::CONFLICT),
        (-1, StatusCode::UNPROCESSABLE_ENTITY),
    ] {
        let guarded = format!("{at}&expected_version={stale}");
        let (status, _) = admin(&h, Method::DELETE, &guarded, None).await;
        assert_eq!(status, want, "{stale}");
    }
    let (status, _) = admin(&h, Method::GET, &at, None).await;
    assert_eq!(status, StatusCode::OK, "still there");
    let guarded = format!("{at}&expected_version={v}");
    let (status, _) = admin(&h, Method::DELETE, &guarded, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let stale = state.cas(scope, "ns", "k", v, write(9), None, 100).await?;
    assert_eq!(stale, switchyard::model::StateWriteOutcome::VersionMismatch);
    let (status, _) = admin(&h, Method::DELETE, &at, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    h.db.teardown().await
}
