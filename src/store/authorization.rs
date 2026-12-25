//! `authorizations` façade. Writes are `pub(crate)`: only a signed-in session
//! (`server::api::authorizations`) creates or changes one (I4, I5).
//!
//! `credential` (a `token` value) is sealed (AAD `authorizations\0credential\0<id>`); on update,
//! `None` keeps the stored value. An `app` authorization's external app must be in its own scope
//! (`authz::scope_rules`); a `delegated` one always uses the built-in `login` app.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, NotSet, QueryFilter,
    QueryOrder, Set,
};
use uuid::Uuid;

use crate::authz::scope_rules::Reference;
use crate::entity::{authorizations, external_apps};
use crate::model::{Authorization, AuthorizationKind, DelegatedFlow, Scope, Slug};
use crate::secret::{Aad, Sealed, Secret, SecretBackend};

use super::conn::{Conn, Writes};
use super::{
    ExternalAppStore, StoreError, check_reference, db_err, in_scope, in_use_err, parse_slug,
    slug_taken,
};

fn aad(id: Uuid) -> Aad<'static> {
    Aad {
        table: "authorizations",
        column: "credential",
        row_id: id,
    }
}

/// An authorization with its row id — what the run's token cache keys an `app` token by.
#[derive(Debug, Clone)]
pub struct StoredAuthorization {
    pub id: Uuid,
    pub authorization: Authorization,
    /// For `app`: the external app's own row id.
    pub app_id: Option<Uuid>,
}

#[derive(Clone)]
pub struct AuthorizationStore<C = DatabaseConnection> {
    db: C,
    w: Writes,
    secrets: Arc<dyn SecretBackend>,
}

impl<C: Conn> AuthorizationStore<C> {
    pub fn new(db: C, secrets: Arc<dyn SecretBackend>) -> Self {
        Self {
            db,
            secrets,
            w: Writes::default(),
        }
    }

    pub(crate) fn with_writes(mut self, w: Writes) -> Self {
        self.w = w;
        self
    }

    pub async fn scope_of(&self, slug: &Slug) -> Result<Option<Scope>, StoreError> {
        Ok(self
            .row_by_slug(slug)
            .await?
            .map(|r| Scope::from_owner(r.owner_id)))
    }

    pub async fn get(
        &self,
        scope: Scope,
        slug: &Slug,
    ) -> Result<Option<Authorization>, StoreError> {
        match self.row_by_slug(slug).await? {
            Some(row) if Scope::from_owner(row.owner_id) == scope => {
                Ok(Some(self.to_stored(row).await?.authorization))
            }
            _ => Ok(None),
        }
    }

    pub async fn list(&self, scope: Scope) -> Result<Vec<Authorization>, StoreError> {
        let rows = authorizations::Entity::find()
            .filter(in_scope(authorizations::Column::OwnerId, scope))
            .order_by_asc(authorizations::Column::Slug)
            .all(&self.db)
            .await
            .map_err(db_err("authorization::list"))?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(self.to_stored(row).await?.authorization);
        }
        Ok(out)
    }

    /// The authorization behind a foreign key, credential opened, whatever its scope.
    pub(crate) async fn get_by_id(
        &self,
        id: Uuid,
    ) -> Result<Option<StoredAuthorization>, StoreError> {
        let row = authorizations::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(db_err("authorization::get_by_id"))?;
        match row {
            Some(row) => Ok(Some(self.to_stored(row).await?)),
            None => Ok(None),
        }
    }

    pub(crate) async fn create(&self, auth: &Authorization) -> Result<(), StoreError> {
        if let Some(existing) = self.scope_of(&auth.slug).await? {
            if existing != auth.scope {
                return Err(slug_taken("authorization", &auth.slug));
            }
            return Err(StoreError::Conflict(format!(
                "authorization {:?} already exists",
                auth.slug.as_str()
            )));
        }
        super::pending_slug::ensure_not_pending(
            &self.db,
            auth.scope,
            super::pending_slug::Held::Object("authorization"),
            "authorization",
            &auth.slug,
        )
        .await?;
        let id = Uuid::new_v4();
        let mut active = self.to_active_model(auth, id).await?;
        active.credential = Set(self.seal(id, auth.credential.as_ref()).await?);
        let txn = self
            .db
            .begin()
            .await
            .map_err(db_err("authorization::create"))?;
        active
            .insert(&txn)
            .await
            .map_err(db_err("authorization::create"))?;
        self.w.bump(&txn).await?;
        txn.commit().await.map_err(db_err("authorization::create"))
    }

    pub(crate) async fn update(&self, auth: &Authorization) -> Result<(), StoreError> {
        let id = self.id_by_slug(auth.scope, &auth.slug).await?;
        let mut active = self.to_active_model(auth, id).await?;
        // A revocation is final and only `revoke` writes it: copying the caller's view here
        // would race a concurrent revoke and silently un-revoke the authorization.
        active.revoked_at = NotSet;
        if auth.credential.is_some() {
            active.credential = Set(self.seal(id, auth.credential.as_ref()).await?);
        } else if !matches!(auth.kind, AuthorizationKind::Token) {
            active.credential = Set(None);
        }
        active.updated_at = Set(Utc::now().into());
        let txn = self
            .db
            .begin()
            .await
            .map_err(db_err("authorization::update"))?;
        active
            .update(&txn)
            .await
            .map_err(db_err("authorization::update"))?;
        self.w.bump(&txn).await?;
        txn.commit().await.map_err(db_err("authorization::update"))
    }

    /// Sets the stored credential (`None` keeps it) and the expiry of an existing authorization
    /// — data of the live row, not of its version (roadmap 2c, T7).
    pub(crate) async fn set_credential(
        &self,
        scope: Scope,
        slug: &Slug,
        credential: Option<&Secret>,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<Uuid, StoreError> {
        let id = self.id_by_slug(scope, slug).await?;
        let mut active = authorizations::ActiveModel {
            id: Set(id),
            expires_at: Set(expires_at.map(Into::into)),
            updated_at: Set(Utc::now().into()),
            ..Default::default()
        };
        if credential.is_some() {
            active.credential = Set(self.seal(id, credential).await?);
        }
        let txn = self
            .db
            .begin()
            .await
            .map_err(db_err("authorization::set_credential"))?;
        active
            .update(&txn)
            .await
            .map_err(db_err("authorization::set_credential"))?;
        self.w.bump(&txn).await?;
        txn.commit()
            .await
            .map_err(db_err("authorization::set_credential"))?;
        Ok(id)
    }

    /// Marks the authorization revoked (`revoked_at`); a revoked one is never used again.
    pub(crate) async fn revoke(&self, scope: Scope, slug: &Slug) -> Result<Uuid, StoreError> {
        let id = self.id_by_slug(scope, slug).await?;
        let txn = self
            .db
            .begin()
            .await
            .map_err(db_err("authorization::revoke"))?;
        authorizations::ActiveModel {
            id: Set(id),
            revoked_at: Set(Some(Utc::now().into())),
            ..Default::default()
        }
        .update(&txn)
        .await
        .map_err(db_err("authorization::revoke"))?;
        self.w.bump(&txn).await?;
        txn.commit()
            .await
            .map_err(db_err("authorization::revoke"))?;
        Ok(id)
    }

    pub(crate) async fn delete(&self, scope: Scope, slug: &Slug) -> Result<Uuid, StoreError> {
        let id = self.id_by_slug(scope, slug).await?;
        let txn = self
            .db
            .begin()
            .await
            .map_err(db_err("authorization::delete"))?;
        authorizations::Entity::delete_by_id(id)
            .exec(&txn)
            .await
            .map_err(in_use_err(
                "authorization::delete",
                format!("authorization {:?}", slug.as_str()),
            ))?;
        self.w.bump(&txn).await?;
        txn.commit()
            .await
            .map_err(db_err("authorization::delete"))?;
        Ok(id)
    }

    pub(crate) async fn id_by_slug(&self, scope: Scope, slug: &Slug) -> Result<Uuid, StoreError> {
        match self.row_by_slug(slug).await? {
            Some(row) if Scope::from_owner(row.owner_id) == scope => Ok(row.id),
            _ => Err(StoreError::NotFound),
        }
    }

    async fn row_by_slug(&self, slug: &Slug) -> Result<Option<authorizations::Model>, StoreError> {
        authorizations::Entity::find()
            .filter(authorizations::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("authorization::row_by_slug"))
    }

    async fn to_active_model(
        &self,
        auth: &Authorization,
        id: Uuid,
    ) -> Result<authorizations::ActiveModel, StoreError> {
        if ::http::HeaderName::try_from(auth.header_name.as_str()).is_err() {
            return Err(StoreError::Conflict(format!(
                "{:?} is not a valid header name",
                auth.header_name
            )));
        }
        let (kind, flow, app_id) = match &auth.kind {
            AuthorizationKind::Delegated(flow) => ("delegated", Some(flow.as_str()), None),
            AuthorizationKind::Token => ("token", None, None),
            AuthorizationKind::App { app } => {
                let apps = ExternalAppStore::new(self.db.clone(), self.secrets.clone());
                let target = check_reference(
                    Reference::AuthorizationApp,
                    auth.scope,
                    apps.scope_of(app).await?,
                )?;
                let app_id = apps.id_by_slug(target, app).await?;
                ("app", Some("client_credentials"), Some(app_id))
            }
        };
        if !auth.placement.is_header() {
            if !matches!(auth.kind, AuthorizationKind::Token) {
                return Err(StoreError::Conflict(
                    "only a token authorization may place its credential in the path".into(),
                ));
            }
            if let Some(problem) =
                crate::model::CredentialPlacement::path_template_problem(&auth.value_template)
            {
                return Err(StoreError::Conflict(problem.into()));
            }
        }
        if auth.credential.is_some() && !matches!(auth.kind, AuthorizationKind::Token) {
            return Err(StoreError::Conflict(
                "only a token authorization stores a credential".into(),
            ));
        }
        Ok(authorizations::ActiveModel {
            id: Set(id),
            version_id: Set(self.w.version_id(auth.scope)?),
            scope_kind: Set(auth.scope.kind().as_db().to_owned()),
            owner_id: Set(auth.scope.owner_id()),
            slug: Set(auth.slug.as_str().to_owned()),
            kind: Set(kind.to_owned()),
            flow: Set(flow.map(str::to_owned)),
            external_app_id: Set(app_id),
            header_name: Set(auth.header_name.clone()),
            value_template: Set(auth.value_template.clone()),
            placement: Set(auth.placement.as_str().to_owned()),
            expires_at: Set(auth.expires_at.map(Into::into)),
            revoked_at: Set(auth.revoked_at.map(Into::into)),
            ..Default::default()
        })
    }

    async fn seal(
        &self,
        id: Uuid,
        secret: Option<&Secret>,
    ) -> Result<Option<serde_json::Value>, StoreError> {
        let Some(secret) = secret else {
            return Ok(None);
        };
        let sealed = self
            .secrets
            .seal(&aad(id), secret)
            .await
            .map_err(|e| StoreError::Internal(format!("sealing a credential: {e}")))?;
        serde_json::to_value(sealed)
            .map(Some)
            .map_err(|e| StoreError::Internal(format!("encoding a sealed credential: {e}")))
    }

    async fn to_stored(
        &self,
        row: authorizations::Model,
    ) -> Result<StoredAuthorization, StoreError> {
        let kind = match (row.kind.as_str(), row.flow.as_deref()) {
            ("delegated", Some("obo")) => AuthorizationKind::Delegated(DelegatedFlow::Obo),
            ("delegated", Some("token_exchange")) => {
                AuthorizationKind::Delegated(DelegatedFlow::TokenExchange)
            }
            ("token", None) => AuthorizationKind::Token,
            ("app", Some("client_credentials")) => {
                let app_id = row.external_app_id.ok_or_else(|| {
                    StoreError::Malformed("authorizations: app without an external app".into())
                })?;
                let app = external_apps::Entity::find_by_id(app_id)
                    .one(&self.db)
                    .await
                    .map_err(db_err("authorization::to_stored"))?
                    .ok_or_else(|| StoreError::Malformed("authorizations: dangling app".into()))?;
                AuthorizationKind::App {
                    app: parse_slug(&app.slug)?,
                }
            }
            (kind, flow) => {
                return Err(StoreError::Malformed(format!(
                    "authorizations: unsupported kind/flow {kind:?}/{flow:?}"
                )));
            }
        };
        let credential = match row.credential {
            None => None,
            Some(value) => {
                let sealed: Sealed = serde_json::from_value(value).map_err(|e| {
                    StoreError::Malformed(format!("authorizations.credential: {e}"))
                })?;
                Some(
                    self.secrets
                        .open(&aad(row.id), &sealed)
                        .await
                        .map_err(|e| {
                            StoreError::Malformed(format!("authorizations.credential: {e}"))
                        })?,
                )
            }
        };
        Ok(StoredAuthorization {
            id: row.id,
            app_id: row.external_app_id,
            authorization: Authorization {
                scope: Scope::from_owner(row.owner_id),
                slug: parse_slug(&row.slug)?,
                kind,
                credential,
                header_name: row.header_name,
                value_template: row.value_template,
                placement: crate::model::CredentialPlacement::parse(&row.placement).ok_or_else(
                    || {
                        StoreError::Malformed(format!(
                            "authorizations.placement {:?}",
                            row.placement
                        ))
                    },
                )?,
                expires_at: row.expires_at.map(|t| t.with_timezone(&Utc)),
                revoked_at: row
                    .revoked_at
                    .map(|t: sea_orm::prelude::DateTimeWithTimeZone| DateTime::<Utc>::from(t)),
            },
        })
    }
}
