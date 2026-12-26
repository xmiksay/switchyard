//! `users` façade: identity, the permission snapshot (design §3) and `user disable`.
//!
//! An account has exactly one login: an OIDC identity `(issuer, subject)` — production, the
//! row is created by the first sign-in and never matched on email — or a local password, the
//! dev/test option behind `SY_PASSWORD_LOGIN` (roadmap R2a/O1), created only by `switchyard user add`.
//! `ck_users_one_login` enforces the "exactly one".
//!
//! `permissions` holds the raw claim strings. For an OIDC user it is the last snapshot read
//! from a validated ID token (`permissions_updated_at` drives `SY_PERMS_TTL`); for a password
//! user it is the locally stored list, authoritative and never expiring.
//!
//! Local passwords are hashed argon2id — a human-chosen password needs a slow KDF, unlike the
//! 256-bit tokens [`super::service_token`] hashes with sha256.

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use chrono::{DateTime, Utc};
use sea_orm::sea_query::Expr;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder, Set,
    TransactionTrait,
};
use uuid::Uuid;

use crate::entity::{authorizations, endpoints, external_apps, instances, scripts, users};

use super::meta::MetaStore;
use super::{StoreError, db_err, json_string_array, strings_to_json};

#[derive(Debug, Clone)]
pub struct NewUser {
    pub email: String,
    /// Plaintext, hashed inside [`UserStore::create`]. Never stored or logged as-is.
    pub password: String,
    /// The local permission list, same strings as the IdP claim.
    pub perms: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserRecord {
    pub id: Uuid,
    /// Informational for an OIDC user (the IdP may change it); the login name of a password user.
    pub email: Option<String>,
    pub display_name: Option<String>,
    pub has_password: bool,
    pub oidc_issuer: Option<String>,
    pub oidc_subject: Option<String>,
    pub permissions: Vec<String>,
    pub permissions_updated_at: Option<DateTime<Utc>>,
    pub disabled_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

impl UserRecord {
    /// A human label for logs and the CLI: email, else display name, else the id.
    pub fn label(&self) -> String {
        self.email
            .clone()
            .or_else(|| self.display_name.clone())
            .unwrap_or_else(|| self.id.to_string())
    }
}

/// What an OIDC sign-in asserts, read from the validated ID token.
#[derive(Debug, Clone)]
pub struct OidcLogin<'a> {
    pub issuer: &'a str,
    pub subject: &'a str,
    pub email: Option<&'a str>,
    pub display_name: Option<&'a str>,
    pub perms: &'a [String],
}

#[derive(Clone)]
pub struct UserStore {
    db: DatabaseConnection,
}

impl UserStore {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// Creates a local-password user (dev/test only). [`StoreError::Conflict`] when another
    /// password user already has this email.
    pub async fn create(&self, new: NewUser) -> Result<UserRecord, StoreError> {
        if self.get_password_user(&new.email).await?.is_some() {
            return Err(StoreError::Conflict(format!(
                "a password user with email {:?} already exists",
                new.email
            )));
        }
        let hash = hash_password(&new.password)?;
        let id = Uuid::new_v4();
        users::ActiveModel {
            id: Set(id),
            email: Set(Some(new.email)),
            password_hash: Set(Some(hash)),
            permissions: Set(strings_to_json(&new.perms)),
            permissions_updated_at: Set(Some(Utc::now().into())),
            ..Default::default()
        }
        .insert(&self.db)
        .await
        .map_err(db_err("user::create"))?;
        self.require(id).await
    }

    /// Creates or refreshes the account bound to `(issuer, subject)` with a fresh permission
    /// snapshot. Matched on the identity only — never on email, which the IdP may let a user
    /// change. The caller has already refused a disabled account or a claim without `member`.
    pub async fn upsert_oidc_login(&self, login: OidcLogin<'_>) -> Result<UserRecord, StoreError> {
        let now: chrono::DateTime<chrono::FixedOffset> = Utc::now().into();
        if let Some(existing) = self
            .get_by_oidc_identity(login.issuer, login.subject)
            .await?
        {
            users::Entity::update_many()
                .col_expr(
                    users::Column::Email,
                    Expr::value(login.email.map(str::to_owned)),
                )
                .col_expr(
                    users::Column::DisplayName,
                    Expr::value(login.display_name.map(str::to_owned)),
                )
                .col_expr(
                    users::Column::Permissions,
                    Expr::value(strings_to_json(login.perms)),
                )
                .col_expr(users::Column::PermissionsUpdatedAt, Expr::value(now))
                .filter(users::Column::Id.eq(existing.id))
                .exec(&self.db)
                .await
                .map_err(db_err("user::upsert_oidc_login(update)"))?;
            return self.require(existing.id).await;
        }
        let id = Uuid::new_v4();
        users::ActiveModel {
            id: Set(id),
            email: Set(login.email.map(str::to_owned)),
            display_name: Set(login.display_name.map(str::to_owned)),
            oidc_issuer: Set(Some(login.issuer.to_owned())),
            oidc_subject: Set(Some(login.subject.to_owned())),
            permissions: Set(strings_to_json(login.perms)),
            permissions_updated_at: Set(Some(now)),
            ..Default::default()
        }
        .insert(&self.db)
        .await
        .map_err(db_err("user::upsert_oidc_login(insert)"))?;
        self.require(id).await
    }

    /// Replaces the snapshot after a successful grant refresh, or sets a password user's list.
    pub async fn set_permissions(&self, id: Uuid, perms: &[String]) -> Result<(), StoreError> {
        let now: chrono::DateTime<chrono::FixedOffset> = Utc::now().into();
        let res = users::Entity::update_many()
            .col_expr(
                users::Column::Permissions,
                Expr::value(strings_to_json(perms)),
            )
            .col_expr(users::Column::PermissionsUpdatedAt, Expr::value(now))
            .filter(users::Column::Id.eq(id))
            .exec(&self.db)
            .await
            .map_err(db_err("user::set_permissions"))?;
        if res.rows_affected == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    /// Sets or clears `disabled_at`. Revoking sessions, grants and OAuth tokens is the caller's
    /// job (`cli::user`), so this stays a single-column write.
    pub async fn set_disabled(&self, id: Uuid, disabled: bool) -> Result<(), StoreError> {
        let value: Option<chrono::DateTime<chrono::FixedOffset>> =
            disabled.then(|| Utc::now().into());
        let res = users::Entity::update_many()
            .col_expr(users::Column::DisabledAt, Expr::value(value))
            .filter(users::Column::Id.eq(id))
            .exec(&self.db)
            .await
            .map_err(db_err("user::set_disabled"))?;
        if res.rows_affected == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub async fn get_by_oidc_identity(
        &self,
        issuer: &str,
        subject: &str,
    ) -> Result<Option<UserRecord>, StoreError> {
        let row = users::Entity::find()
            .filter(users::Column::OidcIssuer.eq(issuer))
            .filter(users::Column::OidcSubject.eq(subject))
            .one(&self.db)
            .await
            .map_err(db_err("user::get_by_oidc_identity"))?;
        row.map(to_model).transpose()
    }

    pub async fn get_by_id(&self, id: Uuid) -> Result<Option<UserRecord>, StoreError> {
        let row = users::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(db_err("user::get_by_id"))?;
        row.map(to_model).transpose()
    }

    async fn require(&self, id: Uuid) -> Result<UserRecord, StoreError> {
        self.get_by_id(id)
            .await?
            .ok_or_else(|| StoreError::Internal("user disappeared immediately after write".into()))
    }

    async fn get_password_user(&self, email: &str) -> Result<Option<users::Model>, StoreError> {
        users::Entity::find()
            .filter(users::Column::Email.eq(email))
            .filter(users::Column::PasswordHash.is_not_null())
            .one(&self.db)
            .await
            .map_err(db_err("user::get_password_user"))
    }

    /// Resolves a CLI argument: a uuid, or an email. An email shared by more than one account
    /// (emails are informational for OIDC users) is a [`StoreError::Conflict`] naming the ids.
    pub async fn find(&self, email_or_id: &str) -> Result<UserRecord, StoreError> {
        if let Ok(id) = Uuid::parse_str(email_or_id) {
            return self.get_by_id(id).await?.ok_or(StoreError::NotFound);
        }
        let rows = users::Entity::find()
            .filter(users::Column::Email.eq(email_or_id))
            .all(&self.db)
            .await
            .map_err(db_err("user::find"))?;
        match rows.len() {
            0 => Err(StoreError::NotFound),
            1 => rows
                .into_iter()
                .next()
                .map(to_model)
                .ok_or(StoreError::NotFound)?,
            _ => Err(StoreError::Conflict(format!(
                "{email_or_id:?} matches several users ({}); pass the id instead",
                rows.iter()
                    .map(|r| r.id.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))),
        }
    }

    pub async fn list(&self) -> Result<Vec<UserRecord>, StoreError> {
        let rows = users::Entity::find()
            .order_by_asc(users::Column::CreatedAt)
            .all(&self.db)
            .await
            .map_err(db_err("user::list"))?;
        rows.into_iter().map(to_model).collect()
    }

    /// Deletes the account and everything it owns. The personal definitions go first, in
    /// dependency order: `endpoint_items`/`script_instances` → instances, instances →
    /// authorizations and authorizations → external apps are `ON DELETE RESTRICT`, which Postgres
    /// checks immediately — the `owner_id` cascade alone would hit them before it reached the
    /// referencing rows.
    pub async fn delete(&self, id: Uuid) -> Result<(), StoreError> {
        let err = db_err("user::delete");
        let txn = self.db.begin().await.map_err(&err)?;
        endpoints::Entity::delete_many()
            .filter(endpoints::Column::OwnerId.eq(id))
            .exec(&txn)
            .await
            .map_err(&err)?;
        scripts::Entity::delete_many()
            .filter(scripts::Column::OwnerId.eq(id))
            .exec(&txn)
            .await
            .map_err(&err)?;
        instances::Entity::delete_many()
            .filter(instances::Column::OwnerId.eq(id))
            .exec(&txn)
            .await
            .map_err(&err)?;
        authorizations::Entity::delete_many()
            .filter(authorizations::Column::OwnerId.eq(id))
            .exec(&txn)
            .await
            .map_err(&err)?;
        external_apps::Entity::delete_many()
            .filter(external_apps::Column::OwnerId.eq(id))
            .exec(&txn)
            .await
            .map_err(&err)?;
        let res = users::Entity::delete_by_id(id)
            .exec(&txn)
            .await
            .map_err(&err)?;
        if res.rows_affected == 0 {
            return Err(StoreError::NotFound);
        }
        MetaStore::bump_generation_in(&txn).await?;
        txn.commit().await.map_err(err)
    }

    /// Replaces a password user's hash. [`StoreError::NotFound`] when no password user has it.
    pub async fn set_password(&self, email: &str, password: &str) -> Result<(), StoreError> {
        let hash = hash_password(password)?;
        let res = users::Entity::update_many()
            .col_expr(users::Column::PasswordHash, Expr::value(Some(hash)))
            .filter(users::Column::Email.eq(email))
            .filter(users::Column::PasswordHash.is_not_null())
            .exec(&self.db)
            .await
            .map_err(db_err("user::set_password"))?;
        if res.rows_affected == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    /// `Ok(None)` uniformly for "no such user", "wrong password" and "not a password account",
    /// so a caller cannot tell them apart from the return shape.
    pub async fn verify_password(
        &self,
        email: &str,
        password: &str,
    ) -> Result<Option<UserRecord>, StoreError> {
        let Some(row) = self.get_password_user(email).await? else {
            return Ok(None);
        };
        let Some(stored_hash) = &row.password_hash else {
            return Ok(None);
        };
        let parsed = PasswordHash::new(stored_hash).map_err(|e| {
            StoreError::Internal(format!("stored password hash is unparsable: {e}"))
        })?;
        if Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok()
        {
            to_model(row).map(Some)
        } else {
            Ok(None)
        }
    }
}

fn hash_password(password: &str) -> Result<String, StoreError> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| StoreError::Internal(format!("hashing password: {e}")))
}

fn to_model(row: users::Model) -> Result<UserRecord, StoreError> {
    Ok(UserRecord {
        id: row.id,
        email: row.email,
        display_name: row.display_name,
        has_password: row.password_hash.is_some(),
        oidc_issuer: row.oidc_issuer,
        oidc_subject: row.oidc_subject,
        permissions: json_string_array(&row.permissions, "users.permissions")?,
        permissions_updated_at: row.permissions_updated_at.map(|t| t.with_timezone(&Utc)),
        disabled_at: row.disabled_at.map(|t| t.with_timezone(&Utc)),
        created_at: row.created_at.with_timezone(&Utc),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_and_verify_roundtrip() {
        let hash = hash_password("correct horse battery staple").unwrap();
        let parsed = PasswordHash::new(&hash).unwrap();
        assert!(
            Argon2::default()
                .verify_password(b"correct horse battery staple", &parsed)
                .is_ok()
        );
        assert!(
            Argon2::default()
                .verify_password(b"wrong password", &parsed)
                .is_err()
        );
    }
}
