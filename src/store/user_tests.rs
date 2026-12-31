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

#[tokio::test]
async fn verify_password_runs_the_dummy_verify_for_an_unknown_email() -> anyhow::Result<()> {
    use crate::store::user_password::dummy_runs;

    let Some(db) = crate::store::test_support::ScratchDb::create().await? else {
        return Ok(());
    };
    let users = UserStore::new(db.db.clone());
    // A password of this test only: the counter is per password, and tests run in parallel.
    let (right, wrong) = (
        Secret::for_tests("user_tests-right"),
        Secret::for_tests("user_tests-wrong"),
    );
    users
        .create(NewUser {
            email: "known@example.com".into(),
            password: right.clone(),
            perms: vec!["member".into()],
        })
        .await?;

    let before = dummy_runs(&right);
    let miss = users.verify_password("nobody@example.com", &right).await?;
    assert!(miss.is_none());
    assert_eq!(
        dummy_runs(&right),
        before + 1,
        "an unknown email must run the dummy verify"
    );

    let wrong_before = dummy_runs(&wrong);
    let hit = users.verify_password("known@example.com", &right).await?;
    assert!(hit.is_some());
    let missed = users.verify_password("known@example.com", &wrong).await?;
    assert!(missed.is_none());
    assert_eq!(
        (dummy_runs(&right), dummy_runs(&wrong)),
        (before + 1, wrong_before),
        "a known email verifies its own hash only"
    );

    db.teardown().await
}
