//! Retention of MCP grants (roadmap 2b O5): a grant lives as long as its OAuth token family and
//! goes an hour after its last token (or its family's absolute lifetime, #76); a grant with a live
//! token, or a young one, stays.

use crate::common;

use anyhow::Result;
use sea_orm::{ConnectionTrait, Statement};

use common::ScratchDb;
use switchyard::server::retention;

async fn exec(db: &ScratchDb, sql: &str) -> Result<()> {
    db.conn
        .execute(Statement::from_string(
            db.conn.get_database_backend(),
            sql.to_owned(),
        ))
        .await?;
    Ok(())
}

async fn count(db: &ScratchDb, sql: &str) -> Result<i64> {
    let row = db
        .conn
        .query_one(Statement::from_string(
            db.conn.get_database_backend(),
            sql.to_owned(),
        ))
        .await?
        .expect("a row");
    Ok(row.try_get("", "n")?)
}

#[tokio::test]
async fn an_mcp_grant_goes_an_hour_after_its_last_token() -> Result<()> {
    let db = ScratchDb::create().await?;
    db.migrate_up().await?;
    let user = db.create_user().await?;
    exec(&db, "INSERT INTO oauth_clients (id, client_name, redirect_uris) VALUES ('00000000-0000-0000-0000-0000000000c1', 'c', '[]')").await?;
    // (grant id, created how long ago, a live token on it?)
    for (id, age, live) in [
        ("a1", "2 hours", false),
        ("b2", "2 hours", true),
        ("c3", "5 minutes", false),
    ] {
        let gid = format!("00000000-0000-0000-0000-0000000000{id}");
        exec(&db, &format!(
            "INSERT INTO grants (id, user_id, kind, oauth_client_id, refresh_token, access_expires_at, created_at) \
             VALUES ('{gid}', '{user}', 'mcp', '00000000-0000-0000-0000-0000000000c1', '{{}}', now(), now() - interval '{age}')"
        )).await?;
        if live {
            exec(&db, &format!(
                "INSERT INTO oauth_tokens (access_token_hash, client_id, user_id, family_id, grant_id, access_expires_at, refresh_expires_at) \
                 VALUES ('h-{id}', '00000000-0000-0000-0000-0000000000c1', '{user}', gen_random_uuid(), '{gid}', now() + interval '1 hour', now() + interval '30 days')"
            )).await?;
        }
    }
    // d4: its one token is unrevoked and its refresh row still in date, but its family began 31
    // days ago — past the absolute lifetime, so the token can never be rotated again (#76).
    let d4 = "00000000-0000-0000-0000-0000000000d4";
    exec(&db, &format!(
        "INSERT INTO grants (id, user_id, kind, oauth_client_id, refresh_token, access_expires_at, created_at) \
         VALUES ('{d4}', '{user}', 'mcp', '00000000-0000-0000-0000-0000000000c1', '{{}}', now(), now() - interval '31 days')"
    )).await?;
    exec(&db, &format!(
        "INSERT INTO oauth_tokens (access_token_hash, refresh_token_hash, client_id, user_id, family_id, grant_id, \
         created_at, access_expires_at, refresh_expires_at) \
         VALUES ('h-d4', 'r-d4', '00000000-0000-0000-0000-0000000000c1', '{user}', gen_random_uuid(), '{d4}', \
         now() - interval '31 days', now() - interval '2 hours', now() + interval '20 days')"
    )).await?;

    retention::sweep(&db.conn, 30).await;
    assert_eq!(
        count(&db, "SELECT count(*) AS n FROM grants WHERE kind = 'mcp'").await?,
        2
    );
    assert_eq!(
        count(
            &db,
            &format!("SELECT count(*) AS n FROM grants WHERE id = '{d4}'")
        )
        .await?,
        0,
        "a grant whose family is past its absolute lifetime is gone"
    );
    assert_eq!(
        count(
            &db,
            "SELECT count(*) AS n FROM grants WHERE id = '00000000-0000-0000-0000-0000000000a1'"
        )
        .await?,
        0,
        "the idle grant is gone"
    );
    db.teardown().await
}
