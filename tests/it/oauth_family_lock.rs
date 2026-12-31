//! Issue #73, store level: a token family changes under one lock. Each test holds a row lock on
//! the token being rotated from a transaction of its own, so a real rotation stops half-way
//! (holding the family lock, waiting for the row), starts the competing redemption, waits until
//! Postgres reports both blocked, and only then lets go — the interleaving a lucky schedule
//! would otherwise have to produce. Without the family lock, a revocation's snapshot predates
//! the rotation's successor and leaves it live; without the user's row lock, so does
//! `user disable`'s delete; without the grant's, a grant delete deadlocks with the rotation (#76).

use anyhow::{Context, Result, bail};

use switchyard::secret::Secret;
use switchyard::store::{CodeRedemption, NewGrant, Stores, TokenGrant};

use crate::common::db_probe::until_blocked;
use crate::oauth_family::{HOUR, World, hold_live_row, world};

/// Proves the single winner: the second rotation of one token gets nothing and kills the family.
/// It would pass without the family lock too (the second one waits on the row instead); the
/// lock itself is what the next two tests prove.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_rotation_waits_for_the_first_and_then_counts_as_reuse() -> Result<()> {
    let w = world().await?;
    let r1 = w
        .oauth
        .issue_token_for_tests(w.grant(), HOUR, Some(HOUR))
        .await?;

    let holder = hold_live_row(&w.db.conn, r1.family_id).await?;
    let first = w.spawn_rotation(&r1)?;
    until_blocked(&w.db.conn, 1).await?;
    let second = w.spawn_rotation(&r1)?;
    until_blocked(&w.db.conn, 2).await?;
    assert!(!first.is_finished() && !second.is_finished());
    holder.commit().await?;

    assert!(first.await?.is_some(), "the first rotation wins");
    assert!(second.await?.is_none(), "the second one is reuse");
    assert_eq!(w.live_in_family(r1.family_id).await?, 0);
    w.db.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reuse_during_a_rotation_revokes_the_successor_it_could_not_see_yet() -> Result<()> {
    let w = world().await?;
    let r1 = w
        .oauth
        .issue_token_for_tests(w.grant(), HOUR, Some(HOUR))
        .await?;
    let r2 = w.rotate(&r1).await?;

    let holder = hold_live_row(&w.db.conn, r1.family_id).await?;
    let rotation = w.spawn_rotation(&r2)?;
    until_blocked(&w.db.conn, 1).await?;
    let reuse = w.spawn_rotation(&r1)?;
    until_blocked(&w.db.conn, 2).await?;
    holder.commit().await?;

    assert!(rotation.await?.is_some(), "R2 rotates to R3");
    assert!(reuse.await?.is_none(), "R1 is reuse");
    assert_eq!(
        w.live_in_family(r1.family_id).await?,
        0,
        "R3, committed while the reuse waited, must be revoked too"
    );
    w.db.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_code_replay_during_the_first_rotation_revokes_its_successor() -> Result<()> {
    let w = world().await?;
    let code = w.new_code().await?;
    let CodeRedemption::Issued { issued: r1, .. } = w.redeem(&code).await? else {
        bail!("the first redemption issues");
    };

    let holder = hold_live_row(&w.db.conn, r1.family_id).await?;
    let rotation = w.spawn_rotation(&r1)?;
    until_blocked(&w.db.conn, 1).await?;
    let (oauth, grant) = (w.oauth.clone(), w.grant());
    let replay = tokio::spawn(async move {
        oauth
            .redeem_code(
                &Secret::for_tests(&code),
                |_| Ok::<_, ()>(grant),
                HOUR,
                Some(HOUR),
            )
            .await
    });
    until_blocked(&w.db.conn, 2).await?;
    holder.commit().await?;

    assert!(rotation.await?.is_some(), "R1 rotates to R2");
    assert!(matches!(replay.await??, CodeRedemption::Invalid));
    assert_eq!(
        w.live_in_family(r1.family_id).await?,
        0,
        "R2, committed while the replay waited, must be revoked too"
    );
    w.db.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_disable_during_a_rotation_leaves_the_user_no_token() -> Result<()> {
    let w = world().await?;
    let r1 = w
        .oauth
        .issue_token_for_tests(w.grant(), HOUR, Some(HOUR))
        .await?;

    let holder = hold_live_row(&w.db.conn, r1.family_id).await?;
    let rotation = w.spawn_rotation(&r1)?;
    until_blocked(&w.db.conn, 1).await?;
    let disable = tokio::spawn(World::disable(
        Stores::for_tests(w.db.conn.clone()),
        w.user_id,
    ));
    until_blocked(&w.db.conn, 2).await?;
    holder.commit().await?;

    assert!(
        rotation.await?.is_some(),
        "the rotation in flight finishes first"
    );
    disable.await??;
    assert_eq!(
        w.tokens_of_user().await?,
        0,
        "the successor, committed before the disable went on, must be deleted too"
    );
    w.db.teardown().await
}

#[tokio::test]
async fn nothing_redeems_for_a_disabled_user() -> Result<()> {
    let w = world().await?;
    let code = w.new_code().await?;
    let r1 = w
        .oauth
        .issue_token_for_tests(w.grant(), HOUR, Some(HOUR))
        .await?;
    w.users().set_disabled(w.user_id, true).await?;

    assert!(matches!(w.redeem(&code).await?, CodeRedemption::Invalid));
    let token = Secret::for_tests(r1.refresh_token.as_deref().context("a refresh")?);
    let rotated = w
        .oauth
        .rotate_refresh_token(&token, Some(w.client_id))
        .await?;
    assert!(rotated.is_none());
    assert_eq!(
        w.tokens_of_user().await?,
        1,
        "only the pair issued before the disable"
    );
    w.db.teardown().await
}

/// The grant's `FOR KEY SHARE` before the burned row (`oauth_redeem`'s lock order, step 3): a
/// rotation stopped at its row already holds the grant, so a grant delete waits on the grant row
/// before its cascade touches any token. Taken after the row instead, the delete would lock the
/// grant and wait on the row the rotation then burns, and the rotation's insert would wait on the
/// grant for its foreign key — a deadlock Postgres breaks by failing one of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_grant_delete_during_a_rotation_waits_for_it_and_takes_its_successor() -> Result<()> {
    let w = world().await?;
    let stores = Stores::for_tests(w.db.conn.clone());
    let grant_id = stores
        .grant()
        .create(NewGrant {
            user_id: w.user_id,
            kind: "mcp",
            oauth_client_id: Some(w.client_id),
            refresh_token: Secret::for_tests("idp-refresh"),
            access_expires_at: chrono::Utc::now(),
        })
        .await?;
    let on_grant = TokenGrant {
        grant_id: Some(grant_id),
        ..w.grant()
    };
    let r1 = w
        .oauth
        .issue_token_for_tests(on_grant, HOUR, Some(HOUR))
        .await?;

    let holder = hold_live_row(&w.db.conn, r1.family_id).await?;
    let rotation = w.spawn_rotation(&r1)?;
    until_blocked(&w.db.conn, 1).await?;
    let grants = stores.grant();
    let delete = tokio::spawn(async move { grants.delete(grant_id).await });
    until_blocked(&w.db.conn, 2).await?;
    assert!(!rotation.is_finished() && !delete.is_finished());
    holder.commit().await?;

    assert!(
        rotation.await?.is_some(),
        "the rotation holding the grant finishes first"
    );
    delete
        .await?
        .context("the grant delete must not deadlock")?;
    assert_eq!(
        w.rows_in_family(r1.family_id).await?,
        0,
        "the cascade, run after the rotation committed, takes its successor too"
    );
    w.db.teardown().await
}
