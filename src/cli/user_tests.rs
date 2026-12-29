use super::*;
use crate::secret::Secret;
use crate::store::NewGrant;
use crate::store::test_support::ScratchDb;

#[test]
fn validate_password_needs_eight_chars() {
    assert!(validate_password(&Secret::for_tests("short")).is_err());
    assert!(validate_password(&Secret::for_tests("longenough")).is_ok());
}

#[test]
fn last_user_guard() {
    assert!(super::last_user_guard(1, false).is_err());
    assert!(super::last_user_guard(1, true).is_ok());
    assert!(super::last_user_guard(2, false).is_ok());
    assert!(super::last_user_guard(0, false).is_err());
}

#[tokio::test]
async fn add_then_perms_then_authenticate() {
    let Some(scratch) = ScratchDb::create().await.expect("scratch db") else {
        return;
    };
    let stores = scratch.stores();
    add(
        &stores,
        "dev@example.com",
        Secret::for_tests("correct horse"),
        vec!["member".into()],
    )
    .await
    .unwrap();
    let err = add(
        &stores,
        "dev@example.com",
        Secret::for_tests("another one"),
        vec![],
    )
    .await
    .unwrap_err();
    assert!(format!("{err:#}").contains("already exists"));
    set_perms(
        &stores,
        "dev@example.com",
        &["member".into(), "admin".into()],
    )
    .await
    .unwrap();
    let user = stores
        .user()
        .verify_password("dev@example.com", &Secret::for_tests("correct horse"))
        .await
        .unwrap()
        .expect("authenticates");
    assert_eq!(user.permissions, ["member", "admin"]);
    scratch.teardown().await.unwrap();
}

#[tokio::test]
async fn disable_revokes_sessions_and_grants_and_enable_reverses_the_block() {
    let Some(scratch) = ScratchDb::create().await.expect("scratch db") else {
        return;
    };
    let stores = scratch.stores();
    let user_id = scratch.create_user().await.unwrap();
    let grant = stores
        .grant()
        .create(NewGrant {
            user_id,
            kind: "session",
            oauth_client_id: None,
            refresh_token: Secret::from_raw("rt".into()),
            access_expires_at: chrono::Utc::now(),
        })
        .await
        .unwrap();
    stores
        .session()
        .create(
            "cookie",
            user_id,
            Some(grant),
            chrono::Utc::now() + chrono::Duration::hours(1),
        )
        .await
        .unwrap();

    let revoked = disable(&stores, &user_id.to_string()).await.unwrap();
    assert_eq!(revoked.grants, 1);
    // The session went with its grant (cascade), so nothing was left to delete directly.
    assert!(stores.session().resolve("cookie").await.unwrap().is_none());
    assert!(stores.grant().get(grant).await.unwrap().is_none());
    let user = stores.user().get_by_id(user_id).await.unwrap().unwrap();
    assert!(user.disabled_at.is_some());

    enable(&stores, &user_id.to_string()).await.unwrap();
    let user = stores.user().get_by_id(user_id).await.unwrap().unwrap();
    assert!(user.disabled_at.is_none());
    scratch.teardown().await.unwrap();
}

#[tokio::test]
async fn delete_refuses_the_last_user_without_force() {
    let Some(scratch) = ScratchDb::create().await.expect("scratch db") else {
        return;
    };
    let stores = scratch.stores();
    add(
        &stores,
        "only@example.com",
        Secret::for_tests("correct horse"),
        vec![],
    )
    .await
    .unwrap();
    assert!(delete(&stores, "only@example.com", false).await.is_err());
    delete(&stores, "only@example.com", true).await.unwrap();
    assert!(stores.user().list().await.unwrap().is_empty());
    scratch.teardown().await.unwrap();
}
