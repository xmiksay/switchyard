//! `store::UserStore`'s identity rules against a real scratch Postgres: an OIDC account is
//! matched on `(issuer, subject)` only, never on email; its snapshot is replaced on every login;
//! a password account and an OIDC account are distinct shapes.

use crate::common;

use anyhow::Result;
use common::ScratchDb;
use switchyard::secret::Secret;
use switchyard::store::{NewUser, OidcLogin, Stores};

fn login<'a>(
    issuer: &'a str,
    subject: &'a str,
    email: &'a str,
    perms: &'a [String],
) -> OidcLogin<'a> {
    OidcLogin {
        issuer,
        subject,
        email: Some(email),
        display_name: None,
        perms,
    }
}

#[tokio::test]
async fn a_second_login_matches_on_issuer_and_subject_and_refreshes_the_snapshot() -> Result<()> {
    let db = ScratchDb::create().await?;
    db.migrate_up().await?;
    let users = Stores::for_tests(db.conn.clone()).user();
    let first_perms = vec!["member".to_owned(), "admin".to_owned()];
    let first = users
        .upsert_oidc_login(login("https://idp", "sub-1", "a@example.com", &first_perms))
        .await?;
    assert_eq!(first.permissions, first_perms);
    assert!(!first.has_password);

    let second_perms = vec!["member".to_owned()];
    let second = users
        .upsert_oidc_login(login(
            "https://idp",
            "sub-1",
            "changed@example.com",
            &second_perms,
        ))
        .await?;
    assert_eq!(
        second.id, first.id,
        "a changed email never splits the account"
    );
    assert_eq!(second.email.as_deref(), Some("changed@example.com"));
    assert_eq!(second.permissions, second_perms);
    assert!(second.permissions_updated_at >= first.permissions_updated_at);

    let other_issuer = users
        .upsert_oidc_login(login(
            "https://other-idp",
            "sub-1",
            "a@example.com",
            &second_perms,
        ))
        .await?;
    assert_ne!(
        other_issuer.id, first.id,
        "same subject, other issuer = other user"
    );
    db.teardown().await
}

#[tokio::test]
async fn an_email_never_claims_another_account() -> Result<()> {
    let db = ScratchDb::create().await?;
    db.migrate_up().await?;
    let users = Stores::for_tests(db.conn.clone()).user();
    let local = users
        .create(NewUser {
            email: "shared@example.com".into(),
            password: switchyard::secret::Secret::for_tests("correct horse battery"),
            perms: vec!["member".into()],
        })
        .await?;
    let perms = vec!["member".to_owned()];
    let oidc = users
        .upsert_oidc_login(login("https://idp", "sub-x", "shared@example.com", &perms))
        .await?;
    assert_ne!(oidc.id, local.id);
    assert!(local.has_password && !oidc.has_password);
    // The CLI cannot guess which one an ambiguous email means.
    assert!(users.find("shared@example.com").await.is_err());
    assert_eq!(users.find(&oidc.id.to_string()).await?.id, oidc.id);
    // A password login never reaches the OIDC account.
    assert_eq!(
        users
            .verify_password(
                "shared@example.com",
                &Secret::for_tests("correct horse battery"),
            )
            .await?
            .map(|u| u.id),
        Some(local.id)
    );
    db.teardown().await
}

#[tokio::test]
async fn disable_and_enable_toggle_disabled_at() -> Result<()> {
    let db = ScratchDb::create().await?;
    db.migrate_up().await?;
    let users = Stores::for_tests(db.conn.clone()).user();
    let id = db.create_user().await?;
    users.set_disabled(id, true).await?;
    assert!(users.get_by_id(id).await?.unwrap().disabled_at.is_some());
    users.set_disabled(id, false).await?;
    assert!(users.get_by_id(id).await?.unwrap().disabled_at.is_none());
    db.teardown().await
}
