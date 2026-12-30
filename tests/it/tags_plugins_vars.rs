//! Issue #53: plugins and scope variables carry tags too. A plugin (an installed one, keyed by
//! its name) is tagged by `admin` and every member reads its tags; a variable is addressed like
//! the vars API addresses it (`space:NAME` / `personal:NAME`, the caller's own), stored under
//! `space:NAME` / `user:<owner>:NAME`, tagged by whoever writes it — nobody reaches another
//! user's — and its value never shows. Uninstalling or deleting forgets the tags.

use crate::api_support;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use api_support::{Harness, admin, approve_all, as_cookie, setup};
use switchyard::model::TagKind;

async fn new_tag(h: &Harness, slug: &str) {
    let (status, body) = admin(h, Method::POST, "/api/tags", Some(json!({"slug": slug}))).await;
    assert_eq!(status, StatusCode::CREATED, "{body:?}");
}

async fn tag(
    h: &Harness,
    cookie: &str,
    kind: &str,
    key: &str,
    tags: &[&str],
) -> (StatusCode, Value) {
    as_cookie(
        h,
        cookie,
        Method::PUT,
        &format!("/api/object_tags/{kind}/{key}"),
        Some(json!({ "tags": tags })),
    )
    .await
}

/// The row of `list` whose `field` is `value`.
fn row<'a>(list: &'a Value, field: &str, value: &str) -> Result<&'a Value> {
    list["items"]
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r[field] == json!(value)))
        .with_context(|| format!("no {field} {value} in {list:?}"))
}

async fn set_var(h: &Harness, cookie: &str, name: &str, scope: &str) {
    let (status, body) = as_cookie(
        h,
        cookie,
        Method::PUT,
        &format!("/api/vars/{name}?scope={scope}"),
        Some(json!({"value": "secret-value-never-shown"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
}

#[tokio::test]
async fn a_personal_variable_is_tagged_by_its_owner_alone() -> Result<()> {
    let h = setup().await?;
    new_tag(&h, "t").await;
    let (alice, a) = h.cookie_for(&["member"]).await?;
    let (_, bob) = h.cookie_for(&["member", "editor", "approver"]).await?;
    set_var(&h, &a, "MY_VAR", "personal").await;

    let (status, body) = tag(&h, &a, "var", "personal:MY_VAR", &["t"]).await;
    assert_eq!((status, &body["tags"]), (StatusCode::OK, &json!(["t"])));
    let stored = format!("user:{alice}:MY_VAR");
    assert_eq!(
        h.stores.tag().of_object(TagKind::Var, &stored).await?,
        ["t"]
    );
    // Another user, and admin, address only their own personal variables — none of that name.
    for stranger in [&bob, &h.admin_cookie] {
        let (status, _) = tag(&h, stranger, "var", "personal:MY_VAR", &["t"]).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = tag(&h, stranger, "var", &stored, &["t"]).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    for bad in ["MY_VAR", "personal:NOPE", "other:MY_VAR"] {
        assert_eq!(
            tag(&h, &a, "var", bad, &[]).await.0,
            StatusCode::NOT_FOUND,
            "{bad}"
        );
    }

    let (status, list) = as_cookie(&h, &a, Method::GET, "/api/vars", None).await;
    assert_eq!(status, StatusCode::OK);
    let mine = row(&list, "name", "MY_VAR")?;
    assert_eq!(mine["tags"], json!(["t"]));
    assert!(!list.to_string().contains("secret-value-never-shown"));

    let (status, _) = as_cookie(
        &h,
        &a,
        Method::DELETE,
        "/api/vars/MY_VAR?scope=personal",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(
        h.stores
            .tag()
            .of_object(TagKind::Var, &stored)
            .await?
            .is_empty()
    );
    h.db.teardown().await
}

#[tokio::test]
async fn a_space_variable_is_tagged_by_admin_and_read_by_every_member() -> Result<()> {
    let h = setup().await?;
    new_tag(&h, "t").await;
    let admin_cookie = h.admin_cookie.clone();
    set_var(&h, &admin_cookie, "SPACE_V", "space").await;
    let (status, body) = tag(&h, &admin_cookie, "var", "space:SPACE_V", &["t"]).await;
    assert_eq!((status, &body["tags"]), (StatusCode::OK, &json!(["t"])));
    assert_eq!(
        h.stores
            .tag()
            .of_object(TagKind::Var, "space:SPACE_V")
            .await?,
        ["t"]
    );

    let (_, member) = h.cookie_for(&["member", "editor"]).await?;
    let (status, _) = tag(&h, &member, "var", "space:SPACE_V", &[]).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (_, list) = as_cookie(&h, &member, Method::GET, "/api/vars?scope=space", None).await;
    assert_eq!(row(&list, "name", "SPACE_V")?["tags"], json!(["t"]));
    h.db.teardown().await
}

#[tokio::test]
async fn an_installed_plugin_is_tagged_by_admin_and_forgets_on_uninstall() -> Result<()> {
    let h = setup().await?;
    new_tag(&h, "t").await;
    let admin_cookie = h.admin_cookie.clone();
    // Only an installed plugin is an object to tag.
    let (status, _) = tag(&h, &admin_cookie, "plugin", "slack", &["t"]).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = admin(
        &h,
        Method::POST,
        "/api/plugins/slack/apply",
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    approve_all(&h).await;

    let (status, body) = tag(&h, &admin_cookie, "plugin", "slack", &["t"]).await;
    assert_eq!((status, &body["tags"]), (StatusCode::OK, &json!(["t"])));
    let (_, member) = h.cookie_for(&["member"]).await?;
    assert_eq!(
        tag(&h, &member, "plugin", "slack", &[]).await.0,
        StatusCode::FORBIDDEN
    );
    let (status, list) = as_cookie(&h, &member, Method::GET, "/api/plugins", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(row(&list, "slug", "slack")?["tags"], json!(["t"]));
    assert_eq!(row(&list, "slug", "github")?["tags"], json!([]));
    let (_, one) = as_cookie(&h, &member, Method::GET, "/api/plugins/slack", None).await;
    assert_eq!(one["tags"], json!(["t"]));

    let (status, body) = admin(&h, Method::DELETE, "/api/plugins/slack", None).await;
    assert!(status.is_success(), "{status} {body:?}");
    approve_all(&h).await;
    assert!(
        h.stores.plugin().get(&"slack".parse()?).await?.is_none(),
        "the approval swept the row"
    );
    assert!(
        h.stores
            .tag()
            .of_object(TagKind::Plugin, "slack")
            .await?
            .is_empty()
    );
    h.db.teardown().await
}
