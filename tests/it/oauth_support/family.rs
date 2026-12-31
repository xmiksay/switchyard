//! The store-level world of the OAuth family tests (`oauth_family_lock`, `oauth_expiry_wait`):
//! a client and a user, pairs, codes and probes of the token table — every test there drives a
//! real redemption into a lock a transaction of the test holds.

use std::time::Duration;

use anyhow::{Context, Result};
use chrono::Utc;
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement, TransactionTrait};
use uuid::Uuid;

use switchyard::secret::Secret;
use switchyard::store::{
    CodeRedemption, IssuedOauthToken, NewOauthClient, NewOauthCode, OauthStore, Stores, TokenGrant,
};

use crate::common::ScratchDb;

pub const HOUR: Duration = Duration::from_secs(3600);

pub struct World {
    pub db: ScratchDb,
    pub oauth: OauthStore,
    pub client_id: Uuid,
    pub user_id: Uuid,
}

pub async fn world() -> Result<World> {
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
    pub fn users(&self) -> switchyard::store::UserStore {
        Stores::for_tests(self.db.conn.clone()).user()
    }

    pub fn grant(&self) -> TokenGrant {
        TokenGrant {
            client_id: self.client_id,
            user_id: self.user_id,
            grant_id: None,
            scope: None,
            resource: None,
        }
    }

    pub async fn rotate(&self, refresh: &IssuedOauthToken) -> Result<IssuedOauthToken> {
        let token = Secret::for_tests(refresh.refresh_token.as_deref().context("a refresh")?);
        self.oauth
            .rotate_refresh_token(&token, Some(self.client_id))
            .await?
            .context("rotation")
    }

    /// Starts a rotation of `refresh` in a task of its own.
    pub fn spawn_rotation(
        &self,
        refresh: &IssuedOauthToken,
    ) -> Result<tokio::task::JoinHandle<Option<IssuedOauthToken>>> {
        let (oauth, client) = (self.oauth.clone(), self.client_id);
        let token = refresh.refresh_token.clone().context("a refresh")?;
        Ok(tokio::spawn(async move {
            oauth
                .rotate_refresh_token(&Secret::for_tests(&token), Some(client))
                .await
                .expect("rotation")
        }))
    }

    pub async fn new_code(&self) -> Result<String> {
        self.new_code_until(Utc::now() + chrono::Duration::minutes(5))
            .await
    }

    pub async fn new_code_until(&self, expires_at: chrono::DateTime<Utc>) -> Result<String> {
        Ok(self
            .oauth
            .create_code(NewOauthCode {
                client_id: self.client_id,
                user_id: self.user_id,
                redirect_uri: "http://client.example/callback".into(),
                code_challenge: "unused".into(),
                code_challenge_method: "S256".into(),
                resource: None,
                scope: None,
                grant_id: None,
                expires_at,
            })
            .await?)
    }

    pub async fn redeem(&self, code: &str) -> Result<CodeRedemption<()>> {
        let grant = self.grant();
        Ok(self
            .oauth
            .redeem_code(
                &Secret::for_tests(code),
                |_| Ok::<_, ()>(grant),
                HOUR,
                Some(HOUR),
            )
            .await?)
    }

    /// `user disable`'s statements, in its order (`cli::user::disable`).
    pub async fn disable(stores: Stores, user: Uuid) -> Result<()> {
        stores.user().set_disabled(user, true).await?;
        stores.oauth().delete_all_for_user(user).await?;
        Ok(())
    }

    pub async fn tokens_of_user(&self) -> Result<i64> {
        self.count(
            "SELECT count(*) AS n FROM oauth_tokens WHERE user_id = $1 AND NOT revoked",
            self.user_id,
        )
        .await
    }

    pub async fn live_in_family(&self, family: Uuid) -> Result<i64> {
        self.count(
            "SELECT count(*) AS n FROM oauth_tokens WHERE family_id = $1 AND NOT revoked",
            family,
        )
        .await
    }

    /// Every row of the family, revoked or not.
    pub async fn rows_in_family(&self, family: Uuid) -> Result<i64> {
        self.count(
            "SELECT count(*) AS n FROM oauth_tokens WHERE family_id = $1",
            family,
        )
        .await
    }

    /// Whether `code` is still unused.
    pub async fn code_unused(&self, code: &str) -> Result<bool> {
        let hash = switchyard::server::auth::hash_token(code);
        let row = self
            .db
            .conn
            .query_one(Statement::from_sql_and_values(
                self.db.conn.get_database_backend(),
                "SELECT NOT used AS unused FROM oauth_codes WHERE code_hash = $1",
                [hash.into()],
            ))
            .await?
            .context("the code row")?;
        Ok(row.try_get("", "unused")?)
    }

    async fn count(&self, sql: &str, id: Uuid) -> Result<i64> {
        let row = self
            .db
            .conn
            .query_one(Statement::from_sql_and_values(
                self.db.conn.get_database_backend(),
                sql,
                [id.into()],
            ))
            .await?
            .context("a count row")?;
        Ok(row.try_get("", "n")?)
    }
}

/// Holds `user`'s row `FOR UPDATE` until the returned transaction ends: a redemption then waits
/// at its user lock, after the family lock and before its burn.
pub async fn hold_user(
    conn: &DatabaseConnection,
    user: Uuid,
) -> Result<sea_orm::DatabaseTransaction> {
    let txn = conn.begin().await?;
    txn.execute(Statement::from_sql_and_values(
        conn.get_database_backend(),
        "SELECT id FROM users WHERE id = $1 FOR UPDATE",
        [user.into()],
    ))
    .await?;
    Ok(txn)
}

/// Holds the row lock on the family's one live token until the returned transaction ends.
pub async fn hold_live_row(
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
