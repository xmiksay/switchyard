//! Issue #76: a redemption compares expiry with the time of its burn (`statement_timestamp()`),
//! not with its transaction's start. Each test stops a real redemption at its user lock — after
//! it began, before its burn — lets the code or refresh token expire meanwhile, then lets go: the
//! redemption must refuse it and leave it unburned. With `now()` it would still see the moment it
//! began, when the token was valid, and redeem it.

use std::time::Duration;

use anyhow::Result;
use chrono::Utc;

use switchyard::secret::Secret;
use switchyard::store::CodeRedemption;

use crate::common::db_probe::until_blocked;
use crate::oauth_family::{HOUR, hold_user, world};

/// How long a token in these tests lives, and how long the test waits beyond it.
const SHORT: Duration = Duration::from_secs(1);
const PAST_IT: Duration = Duration::from_millis(1_300);

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refresh_token_that_expired_during_the_wait_is_not_rotated() -> Result<()> {
    let w = world().await?;
    let r1 = w
        .oauth
        .issue_token_for_tests(w.grant(), HOUR, Some(SHORT))
        .await?;

    let holder = hold_user(&w.db.conn, w.user_id).await?;
    let rotation = w.spawn_rotation(&r1)?;
    until_blocked(&w.db.conn, 1).await?;
    tokio::time::sleep(PAST_IT).await;
    holder.commit().await?;

    assert!(rotation.await?.is_none(), "expired while it waited");
    assert_eq!(
        (
            w.live_in_family(r1.family_id).await?,
            w.rows_in_family(r1.family_id).await?
        ),
        (1, 1),
        "the token is neither burned nor succeeded"
    );
    w.db.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_code_that_expired_during_the_wait_is_not_redeemed() -> Result<()> {
    let w = world().await?;
    let code = w
        .new_code_until(Utc::now() + chrono::Duration::from_std(SHORT)?)
        .await?;

    let holder = hold_user(&w.db.conn, w.user_id).await?;
    let (oauth, grant, presented) = (w.oauth.clone(), w.grant(), code.clone());
    let redemption = tokio::spawn(async move {
        oauth
            .redeem_code(
                &Secret::for_tests(&presented),
                |_| Ok::<_, ()>(grant),
                HOUR,
                Some(HOUR),
            )
            .await
    });
    until_blocked(&w.db.conn, 1).await?;
    tokio::time::sleep(PAST_IT).await;
    holder.commit().await?;

    assert!(matches!(redemption.await??, CodeRedemption::Invalid));
    assert!(w.code_unused(&code).await?, "the code is not burned");
    assert_eq!(w.tokens_of_user().await?, 0, "nothing was issued");
    w.db.teardown().await
}
