//! Issue #73, store level: a token family changes under one lock. Each test holds a row lock on
//! the token being rotated from a transaction of its own, so a real rotation stops half-way
//! (holding the family lock, waiting for the row), starts the competing redemption, waits until
//! Postgres reports both blocked, and only then lets go — the interleaving a lucky schedule
//! would otherwise have to produce. Without the family lock, a revocation's snapshot predates
//! the rotation's successor and leaves it live.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::Utc;
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement, TransactionTrait};
use uuid::Uuid;

use switchyard::secret::Secret;
use switchyard::store::{
    CodeRedemption, IssuedOauthToken, NewOauthClient, NewOauthCode, OauthStore, Stores, TokenGrant,
};

use crate::common::ScratchDb;

const HOUR: Duration = Duration::from_secs(3600);

struct World {
    db: ScratchDb,
    oauth: OauthStore,
    client_id: Uuid,
    user_id: Uuid,
}

async fn world() -> Result<World> {
    let db = ScratchDb::create().await?;
    let user_id = db.create_user().await?;
    let oauth = Stores::for_tests(db.conn.clone()).oauth();
    let (client, _) = oauth
        .register_client(
            NewOauthClient {
                client_name: "cc".into(),
                redirect_uris: vec!["http://client.example/callback".into()],
                grant_types: vec!["authorization_code".into(), "refresh_token".into()],
                token_endpoint_auth_method: "none".into(),
                scope: None,
            },
            false,
        )
        .await?;
    Ok(World {
        db,
        oauth,
        client_id: client.id,
        user_id,
    })
}

impl World {
    fn grant(&self) -> TokenGrant {
        TokenGrant {
            client_id: self.client_id,
            user_id: self.user_id,
            grant_id: None,
            scope: None,
            resource: None,
        }
    }

    async fn rotate(&self, refresh: &IssuedOauthToken) -> Result<IssuedOauthToken> {
        let token = Secret::for_tests(refresh.refresh_token.as_deref().context("a refresh")?);
        self.oauth
            .rotate_refresh_token(&token, self.client_id)
            .await?
            .context("rotation")
    }

    /// Starts a rotation of `refresh` in a task of its own.
    fn spawn_rotation(
        &self,
        refresh: &IssuedOauthToken,
    ) -> Result<tokio::task::JoinHandle<Option<IssuedOauthToken>>> {
        let (oauth, client) = (self.oauth.clone(), self.client_id);
        let token = refresh.refresh_token.clone().context("a refresh")?;
        Ok(tokio::spawn(async move {
            oauth
                .rotate_refresh_token(&Secret::for_tests(&token), client)
                .await
                .expect("rotation")
        }))
    }

    async fn live_in_family(&self, family: Uuid) -> Result<i64> {
        let row = self
            .db
            .conn
            .query_one(Statement::from_sql_and_values(
                self.db.conn.get_database_backend(),
                "SELECT count(*) AS n FROM oauth_tokens WHERE family_id = $1 AND NOT revoked",
                [family.into()],
            ))
            .await?
            .context("a count row")?;
        Ok(row.try_get("", "n")?)
    }
}

/// Holds the row lock on the family's one live token until the returned transaction ends.
async fn hold_live_row(
    conn: &DatabaseConnection,
    family: Uuid,
) -> Result<sea_orm::DatabaseTransaction> {
    let txn = conn.begin().await?;
    txn.execute(Statement::from_sql_and_values(
        conn.get_database_backend(),
        "SELECT id FROM oauth_tokens WHERE family_id = $1 AND NOT revoked FOR UPDATE",
        [family.into()],
    ))
    .await?;
    Ok(txn)
}

/// Waits until `n` backends of this database wait for a lock.
async fn until_blocked(conn: &DatabaseConnection, n: i64) -> Result<()> {
    for _ in 0..500 {
        let row = conn
            .query_one(Statement::from_string(
                conn.get_database_backend(),
                "SELECT count(*) AS n FROM pg_locks l JOIN pg_stat_activity a ON a.pid = l.pid \
                 WHERE NOT l.granted AND a.datname = current_database()",
            ))
            .await?
            .context("a count row")?;
        if row.try_get::<i64>("", "n")? >= n {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    bail!("{n} blocked backends never showed up")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_rotation_waits_for_the_first_and_then_counts_as_reuse() -> Result<()> {
    let w = world().await?;
    let r1 = w.oauth.issue_token(w.grant(), HOUR, Some(HOUR)).await?;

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
    let r1 = w.oauth.issue_token(w.grant(), HOUR, Some(HOUR)).await?;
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
    let code = w
        .oauth
        .create_code(NewOauthCode {
            client_id: w.client_id,
            user_id: w.user_id,
            redirect_uri: "http://client.example/callback".into(),
            code_challenge: "unused".into(),
            code_challenge_method: "S256".into(),
            resource: None,
            scope: None,
            grant_id: None,
            expires_at: Utc::now() + chrono::Duration::minutes(5),
        })
        .await?;
    let grant = w.grant();
    let redeem = |oauth: OauthStore, code: String, grant: TokenGrant| async move {
        oauth
            .redeem_code(
                &Secret::for_tests(&code),
                |_| Ok::<_, ()>(grant),
                HOUR,
                Some(HOUR),
            )
            .await
    };
    let CodeRedemption::Issued { issued: r1, .. } =
        redeem(w.oauth.clone(), code.clone(), grant.clone()).await?
    else {
        bail!("the first redemption issues");
    };

    let holder = hold_live_row(&w.db.conn, r1.family_id).await?;
    let rotation = w.spawn_rotation(&r1)?;
    until_blocked(&w.db.conn, 1).await?;
    let replay = tokio::spawn(redeem(w.oauth.clone(), code, grant));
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
