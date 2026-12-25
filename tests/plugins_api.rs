//! Fáze 5: `/api/plugins*` — every member reads, only `admin` applies or uninstalls (others get
//! the `404` of a missing route), a preview writes nothing, a conflict is `409 plugin_conflict`,
//! the token never comes back in any response, and the approval screen labels the plugin.

mod common;
mod fixture;
mod nested_support;
mod plugin_support;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use common::versions;
use nested_support::{World, world};
use plugin_support::slug;

const TOKEN: &str = "github-plugin-token-value-never-shown";

async fn call(
    w: &World,
    method: Method,
    path: &str,
    cookie: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    w.json(method, path, None, Some(cookie), body).await
}

#[tokio::test]
async fn members_read_and_only_an_admin_changes() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    let (_, member) = w.cookie(&["member"]).await?;
    let (status, list) = call(&w, Method::GET, "/api/plugins", &member, None).await;
    assert_eq!(status, StatusCode::OK);
    let names: Vec<&str> = list
        .as_array()
        .expect("a list")
        .iter()
        .filter_map(|p| p["slug"].as_str())
        .collect();
    assert_eq!(names, ["github", "gitlab", "slack", "telegram"]);
    assert!(list[0]["installed"].is_null());
    let (status, presets) = call(&w, Method::GET, "/api/plugins/presets", &member, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        presets
            .as_array()
            .expect("presets")
            .iter()
            .any(|p| { p["plugin"] == "github" && p["verify"]["header"] == "x-hub-signature-256" })
    );
    let (status, _) = call(&w, Method::GET, "/api/plugins/nope", &member, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    for perms in [
        &["member"][..],
        &["member", "editor"],
        &["member", "approver"],
    ] {
        let (_, cookie) = w.cookie(perms).await?;
        let (status, _) = call(
            &w,
            Method::POST,
            "/api/plugins/github/apply",
            &cookie,
            Some(json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{perms:?}");
        let (status, _) = call(&w, Method::DELETE, "/api/plugins/github", &cookie, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{perms:?}");
    }
    let (_, nobody) = w.cookie(&[]).await?;
    let (status, _) = call(&w, Method::GET, "/api/plugins", &nobody, None).await;
    assert_ne!(status, StatusCode::OK);
    Ok(())
}

#[tokio::test]
async fn preview_install_detail_and_uninstall_never_show_the_token() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    let admin = w.admin_cookie.clone();
    let body = json!({"secrets": {"token": {"value": TOKEN}}});
    let (status, preview) = call(
        &w,
        Method::POST,
        "/api/plugins/github/apply?dry_run=true",
        &admin,
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview:?}");
    assert_eq!(preview["dry_run"], true);
    assert!(w.stores.plugin().get(&slug("github")).await?.is_none());

    let (status, report) = call(
        &w,
        Method::POST,
        "/api/plugins/github/apply",
        &admin,
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{report:?}");
    assert_eq!(report["missing"], json!([]));
    let mut seen = vec![preview, report];
    let (_, list) = call(&w, Method::GET, "/api/plugins", &admin, None).await;
    let github = list.as_array().expect("list")[0].clone();
    assert_eq!(github["installed"]["version"], "1.0.0");
    assert!(github["pending_changes"].as_u64().unwrap_or_default() > 0);
    seen.push(list);
    let (status, detail) = call(&w, Method::GET, "/api/plugins/github", &admin, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["config"][0]["has_value"], true);
    assert_eq!(detail["hooks"][0]["slug"], "github-events");
    assert_eq!(detail["hooks"][0]["enabled"], false);
    assert!(
        detail["setup"]
            .as_str()
            .unwrap_or_default()
            .contains("Webhooks")
    );
    seen.push(detail);

    // The approval screen labels every entry with the plugin.
    let (_, sets) = call(&w, Method::GET, "/api/changes", &admin, None).await;
    let entries = sets[0]["entries"].as_array().expect("entries");
    assert!(
        entries
            .iter()
            .all(|e| e["plugin"] == json!({"slug": "github", "version": "1.0.0"}))
    );
    let any = entries[0]["version_id"].as_str().expect("id").to_owned();
    let (_, set) = call(
        &w,
        Method::GET,
        &format!("/api/changes/{any}"),
        &admin,
        None,
    )
    .await;
    seen.push(sets);
    seen.push(set);

    versions::approve_all(&w.stores, w.admin_id).await?;
    let (_, auth) = call(
        &w,
        Method::GET,
        "/api/authorizations/github-token",
        &admin,
        None,
    )
    .await;
    assert_eq!(auth["has_credential"], true);
    seen.push(auth);
    let (status, gone) = call(&w, Method::DELETE, "/api/plugins/github", &admin, None).await;
    assert_eq!(status, StatusCode::OK, "{gone:?}");
    assert_eq!(gone["removed"], false);
    seen.push(gone);
    for value in &seen {
        assert!(!value.to_string().contains(TOKEN), "{value}");
    }
    Ok(())
}

#[tokio::test]
async fn a_collision_is_a_409_naming_the_object() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    let mut svc = nested_support::service(&w.fixture)?;
    svc.slug = slug("github");
    versions::put(&w.stores, w.admin_id, vec![versions::service(&svc, &[])]).await?;
    for path in [
        "/api/plugins/github/apply?dry_run=true",
        "/api/plugins/github/apply",
    ] {
        let (status, body) = call(&w, Method::POST, path, &w.admin_cookie, Some(json!({}))).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body:?}");
        assert_eq!(body["error"], "plugin_conflict");
        assert_eq!(
            body["conflicts"],
            json!([{"kind": "service", "slug": "github", "owner": "space"}])
        );
    }
    assert!(w.stores.plugin().get(&slug("github")).await?.is_none());
    Ok(())
}
