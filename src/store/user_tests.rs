use super::*;

#[test]
fn new_user_debug_never_prints_the_password() {
    let new = NewUser {
        email: "a@example.com".into(),
        password: Secret::for_tests("user-hunter2"),
        perms: vec!["member".into()],
    };
    let out = format!("{new:?}");
    assert!(!out.contains("hunter2"), "{out}");
    assert!(out.contains("a@example.com"));
}

/// A current-thread runtime keeps the whole call on this thread, where the counter lives.
#[tokio::test(flavor = "current_thread")]
async fn verify_password_runs_the_dummy_verify_for_an_unknown_email() -> anyhow::Result<()> {
    use crate::store::user_password::dummy_runs;

    let Some(db) = crate::store::test_support::ScratchDb::create().await? else {
        return Ok(());
    };
    let users = UserStore::new(db.db.clone());
    users
        .create(NewUser {
            email: "known@example.com".into(),
            password: Secret::for_tests("right"),
            perms: vec!["member".into()],
        })
        .await?;

    let before = dummy_runs();
    let miss = users
        .verify_password("nobody@example.com", &Secret::for_tests("right"))
        .await?;
    assert!(miss.is_none());
    assert_eq!(
        dummy_runs(),
        before + 1,
        "an unknown email must run the dummy verify"
    );

    let hit = users
        .verify_password("known@example.com", &Secret::for_tests("right"))
        .await?;
    assert!(hit.is_some());
    let wrong = users
        .verify_password("known@example.com", &Secret::for_tests("wrong"))
        .await?;
    assert!(wrong.is_none());
    assert_eq!(
        dummy_runs(),
        before + 1,
        "a known email verifies its own hash only"
    );

    db.teardown().await
}
