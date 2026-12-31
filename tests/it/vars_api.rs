//! `/api/vars` (roadmap Fáze 12): scope variables are write-only — no response carries a value,
//! the stored one is sealed — session-only, personal ones their owner's, space ones `admin`'s,
//! and a name must be a valid, unreserved variable name. A value run output will not mask (under
//! 8 bytes or a number, #72) is saved with a warning.

use crate::api_support;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use serde_json::json;

use api_support::{admin, bearer, setup, with_cookie};
use switchyard::model::Scope;

#[tokio::test]
async fn a_value_is_write_only_and_sealed() -> Result<()> {
    let h = setup().await?;
    let secret = "very-s3cret-value";
    let (status, set) = admin(
        &h,
        Method::PUT,
        "/api/vars/API_TOKEN",
        Some(json!({"value": secret})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{set:?}");
    assert_eq!(set["name"], "API_TOKEN");
    assert_eq!(set["scope"], "personal");
    assert!(set.get("warnings").is_none(), "a maskable value: {set:?}");
    let (status, list) = admin(&h, Method::GET, "/api/vars", None).await;
    assert_eq!(status, StatusCode::OK);
    let text = list.to_string();
    assert!(
        text.contains("API_TOKEN") && !text.contains(secret),
        "{text}"
    );

    let row =
        h.db.conn
            .query_one(Statement::from_string(
                DatabaseBackend::Postgres,
                "SELECT value::text AS v FROM scope_vars".to_owned(),
            ))
            .await?
            .context("a row")?;
    let stored: String = row.try_get("", "v")?;
    assert!(!stored.contains(secret), "stored sealed");

    let opened = h
        .stores
        .var()
        .values(h.admin_scope(), &["API_TOKEN".to_owned()].into())
        .await?;
    assert_eq!(opened.len(), 1);

    // Replace, then delete.
    let (status, _) = admin(
        &h,
        Method::PUT,
        "/api/vars/API_TOKEN",
        Some(json!({"value": "other"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = admin(&h, Method::DELETE, "/api/vars/API_TOKEN", None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = admin(&h, Method::DELETE, "/api/vars/API_TOKEN", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A bearer token never reaches it.
    let (status, _) = bearer(&h, Method::GET, "/api/vars", &h.mcp_token, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    h.db.teardown().await
}

#[tokio::test]
async fn names_and_values_are_checked() -> Result<()> {
    let h = setup().await?;
    for (name, value) in [
        ("lower", "x"),
        ("SY_RUN", "x"),
        ("LD_PRELOAD", "x"),
        ("PATH", "x"),
        ("OK_NAME", ""),
    ] {
        let (status, body) = admin(
            &h,
            Method::PUT,
            &format!("/api/vars/{name}"),
            Some(json!({"value": value})),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{name}: {body:?}");
    }
    h.db.teardown().await
}

#[tokio::test]
async fn space_variables_are_admins_and_personal_ones_their_owners() -> Result<()> {
    let h = setup().await?;
    let (_, editor) = h.cookie_for(&["member", "editor", "approver"]).await?;
    let (bob, member) = h.cookie_for(&["member"]).await?;
    let put = json!({"value": "v"});
    let (status, _) = with_cookie(
        &h,
        &editor,
        Method::PUT,
        "/api/vars/SPACE_KEY?scope=space",
        Some(put.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "an editor never writes one");
    let (status, _) = admin(
        &h,
        Method::PUT,
        "/api/vars/SPACE_KEY?scope=space",
        Some(put.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = admin(&h, Method::PUT, "/api/vars/MINE", Some(put.clone())).await;
    assert_eq!(status, StatusCode::OK);

    // Bob sees the space's names, not the admin's personal ones, and sets his own.
    let (_, list) = with_cookie(&h, &member, Method::GET, "/api/vars", None).await;
    let names: Vec<&str> = list["items"]
        .as_array()
        .context("a list")?
        .iter()
        .filter_map(|v| v["name"].as_str())
        .collect();
    assert_eq!(names, ["SPACE_KEY"]);
    let (status, _) = with_cookie(&h, &member, Method::DELETE, "/api/vars/MINE", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "not his");
    let (status, _) = with_cookie(&h, &member, Method::PUT, "/api/vars/MINE", Some(put)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(h.stores.var().list(Scope::User(bob)).await?.len(), 1);
    assert_eq!(h.stores.var().list(h.admin_scope()).await?.len(), 1);
    h.db.teardown().await
}

/// #72: a value under 8 bytes or a number is saved, but the response says it will show unmasked.
#[tokio::test]
async fn a_value_masking_will_not_find_is_saved_with_a_warning() -> Result<()> {
    let h = setup().await?;
    for (value, says) in [
        ("pw42", "too short"),
        ("443", "too short"),
        ("12345678", "number"),
    ] {
        let (status, set) = admin(
            &h,
            Method::PUT,
            "/api/vars/WEAK",
            Some(json!({"value": value})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{set:?}");
        let warnings = set["warnings"].as_array().context("warnings")?;
        assert_eq!(warnings.len(), 1, "{set:?}");
        let text = warnings[0].as_str().unwrap_or_default();
        assert!(text.contains(says) && !text.contains(value), "{text}");
    }
    let (_, list) = admin(&h, Method::GET, "/api/vars", None).await;
    assert!(!list.to_string().contains("warnings"), "{list}");
    h.db.teardown().await
}
