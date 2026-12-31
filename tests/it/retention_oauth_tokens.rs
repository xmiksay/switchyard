//! Retention of OAuth tokens (#76): a family goes whole, `SY_RETENTION_DAYS` after the last
//! moment any of its tokens was usable — its newest access token's expiry, or its refresh tokens'
//! end cut at the family's absolute lifetime (30 days from its first row). A family still in use
//! keeps its old revoked rows (reuse detection) and its first row (the absolute lifetime).

use crate::common;

use anyhow::{Context, Result};
use sea_orm::{ConnectionTrait, Statement};

use common::ScratchDb;
use switchyard::server::retention;

const CLIENT: &str = "00000000-0000-0000-0000-0000000000c1";

/// One token row: `(family, created, access expires, refresh expires, revoked)`, the times in
/// days from now (negative: past).
type Row = (&'static str, i32, i32, Option<i32>, bool);

async fn insert(db: &ScratchDb, user: uuid::Uuid, n: usize, row: Row) -> Result<()> {
    let (family, created, access, refresh, revoked) = row;
    let family = format!("00000000-0000-0000-0000-0000000000{family}");
    let at = |days: i32| format!("now() + make_interval(days => {days})");
    // A row without a refresh token has neither its hash nor its expiry (`insert_token`).
    let refresh_hash = refresh.map_or_else(|| "NULL".to_owned(), |_| format!("'r-{n}'"));
    let refresh = refresh.map_or_else(|| "NULL".to_owned(), at);
    db.conn
        .execute(Statement::from_string(
            db.conn.get_database_backend(),
            format!(
                "INSERT INTO oauth_tokens (access_token_hash, refresh_token_hash, client_id, \
                 user_id, family_id, revoked, created_at, access_expires_at, refresh_expires_at) \
                 VALUES ('a-{n}', {refresh_hash}, '{CLIENT}', '{user}', '{family}', {revoked}, \
                 {}, {}, {refresh})",
                at(created),
                at(access)
            ),
        ))
        .await?;
    Ok(())
}

async fn rows_of(db: &ScratchDb, family: &str) -> Result<i64> {
    let row = db
        .conn
        .query_one(Statement::from_string(
            db.conn.get_database_backend(),
            format!(
                "SELECT count(*) AS n FROM oauth_tokens \
                 WHERE family_id = '00000000-0000-0000-0000-0000000000{family}'"
            ),
        ))
        .await?
        .context("a count row")?;
    Ok(row.try_get("", "n")?)
}

#[tokio::test]
async fn dead_families_go_whole_and_live_ones_keep_every_row() -> Result<()> {
    let db = ScratchDb::create().await?;
    let user = db.create_user().await?;
    db.conn
        .execute_unprepared(&format!(
            "INSERT INTO oauth_clients (id, client_name, redirect_uris) VALUES ('{CLIENT}', 'c', '[]')"
        ))
        .await?;
    let rows: [Row; 8] = [
        // a1: rotated once, every token dead for ~69 days — purged.
        ("a1", -100, -100, Some(-70), true),
        ("a1", -99, -99, Some(-69), false),
        // b2: in use — an old revoked row (long expired) beside its live successor — kept whole.
        ("b2", -25, -25, Some(-1), true),
        ("b2", -1, 1, Some(29), false),
        // c3: dead for 10 days only — kept.
        ("c3", -40, -40, Some(-10), false),
        // d4: its refresh token ended 15 days ago, but the family's absolute lifetime (from 70
        // days ago) ended 40 days ago — purged.
        ("d4", -70, -70, Some(-40), true),
        ("d4", -45, -45, Some(-15), false),
        // e5: access only (no refresh token), expired 40 days ago — purged.
        ("e5", -40, -40, None, false),
    ];
    for (n, row) in rows.into_iter().enumerate() {
        insert(&db, user, n, row).await?;
    }

    retention::sweep(&db.conn, 30).await;

    let mut left = Vec::new();
    for family in ["a1", "b2", "c3", "d4", "e5"] {
        left.push((family, rows_of(&db, family).await?));
    }
    assert_eq!(
        left,
        [("a1", 0), ("b2", 2), ("c3", 1), ("d4", 0), ("e5", 0)]
    );

    // `0` keeps everything.
    insert(&db, user, 100, ("f6", -400, -400, Some(-370), true)).await?;
    retention::sweep(&db.conn, 0).await;
    assert_eq!(rows_of(&db, "f6").await?, 1);
    db.teardown().await
}

/// The purge deletes in batches of whole families and still reaches every dead one.
#[tokio::test]
async fn the_purge_goes_through_every_batch() -> Result<()> {
    let db = ScratchDb::create().await?;
    let user = db.create_user().await?;
    db.conn
        .execute_unprepared(&format!(
            "INSERT INTO oauth_clients (id, client_name, redirect_uris) VALUES ('{CLIENT}', 'c', '[]')"
        ))
        .await?;
    let rows: [Row; 5] = [
        ("a1", -100, -100, Some(-70), true),
        ("a1", -99, -99, Some(-69), false),
        ("b2", -90, -90, Some(-60), false),
        ("c3", -80, -80, Some(-50), false),
        ("d4", -1, 1, Some(29), false),
    ];
    for (n, row) in rows.into_iter().enumerate() {
        insert(&db, user, n, row).await?;
    }

    let before = chrono::Utc::now() - chrono::Duration::days(30);
    let deleted = switchyard::store::OauthStore::new(db.conn.clone())
        .purge_dead_families(before, 1)
        .await?;
    assert_eq!(deleted, 4, "every row of the three dead families");
    let mut left = Vec::new();
    for family in ["a1", "b2", "c3", "d4"] {
        left.push((family, rows_of(&db, family).await?));
    }
    assert_eq!(left, [("a1", 0), ("b2", 0), ("c3", 0), ("d4", 1)]);
    db.teardown().await
}
