//! Issue #76: a redemption compares expiry with the time of its burn (`statement_timestamp()`),
//! not with its transaction's start. Each test stops a real redemption at its user lock — after
//! it began, before its burn — and proves on the database's own clock that the code or refresh
//! token was still valid then; it lets it expire meanwhile, then lets go: the redemption must
//! refuse it and leave it unburned. With `now()` it would still see the moment it began, when
//! the token was valid, and redeem it. Every expiry here is set and compared on the database's
//! clock, so no skew between it and the test's clock can decide the outcome.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::Utc;
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement};

use switchyard::secret::Secret;
use switchyard::store::CodeRedemption;

use crate::common::db_probe::until_blocked;
use crate::oauth_family::{HOUR, hold_user, world};

/// How long after the database's clock now the code or token expires: long enough for the
/// redemption to start and block, which the test then checks rather than assumes.
const VALID_FOR: &str = "3 seconds";

/// The row a test watches — `(table, its key column)` — keyed by text: a refresh token's family
/// (a fresh one has one row), a code's hash.
type Target = (&'static str, &'static str);
const REFRESH: Target = ("oauth_tokens", "family_id::text");
const CODE: Target = ("oauth_codes", "code_hash");

/// Sets `column` of the row `target` names to [`VALID_FOR`] from the database's clock.
async fn expire_soon(
    db: &DatabaseConnection,
    target: Target,
    column: &str,
    key: &str,
) -> Result<()> {
    let (table, key_col) = target;
    let sql = format!(
        "UPDATE {table} SET {column} = clock_timestamp() + interval '{VALID_FOR}' \
         WHERE {key_col} = $1"
    );
    db.execute(Statement::from_sql_and_values(
        db.get_database_backend(),
        sql,
        [key.into()],
    ))
    .await?;
    Ok(())
}

/// Whether `column` of the row is still in the future on the database's clock.
async fn still_valid(
    db: &DatabaseConnection,
    target: Target,
    column: &str,
    key: &str,
) -> Result<bool> {
    let row = db
        .query_one(Statement::from_sql_and_values(
            db.get_database_backend(),
            format!(
                "SELECT {column} > clock_timestamp() AS valid FROM {} WHERE {} = $1",
                target.0, target.1
            ),
            [key.into()],
        ))
        .await?
        .context("the row")?;
    Ok(row.try_get("", "valid")?)
}

/// Waits until the database's clock passes `column` of the row.
async fn until_expired(
    db: &DatabaseConnection,
    target: Target,
    column: &str,
    key: &str,
) -> Result<()> {
    for _ in 0..200 {
        if !still_valid(db, target, column, key).await? {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    bail!("{} never expired", target.0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refresh_token_that_expired_during_the_wait_is_not_rotated() -> Result<()> {
    let w = world().await?;
    let conn = &w.db.conn;
    let r1 = w
        .oauth
        .issue_token_for_tests(w.grant(), HOUR, Some(HOUR))
        .await?;
    let family = r1.family_id.to_string();
    expire_soon(conn, REFRESH, "refresh_expires_at", &family).await?;

    let holder = hold_user(conn, w.user_id).await?;
    let rotation = w.spawn_rotation(&r1)?;
    until_blocked(conn, 1).await?;
    assert!(
        still_valid(conn, REFRESH, "refresh_expires_at", &family).await?,
        "the rotation began while the token was valid"
    );
    until_expired(conn, REFRESH, "refresh_expires_at", &family).await?;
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
    let conn = &w.db.conn;
    let code = w
        .new_code_until(Utc::now() + chrono::Duration::hours(1))
        .await?;
    let hash = switchyard::server::auth::hash_token(&code);
    expire_soon(conn, CODE, "expires_at", &hash).await?;

    let holder = hold_user(conn, w.user_id).await?;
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
    until_blocked(conn, 1).await?;
    assert!(
        still_valid(conn, CODE, "expires_at", &hash).await?,
        "the redemption began while the code was valid"
    );
    until_expired(conn, CODE, "expires_at", &hash).await?;
    holder.commit().await?;

    assert!(matches!(redemption.await??, CodeRedemption::Invalid));
    assert!(w.code_unused(&code).await?, "the code is not burned");
    assert_eq!(w.tokens_of_user().await?, 0, "nothing was issued");
    w.db.teardown().await
}
