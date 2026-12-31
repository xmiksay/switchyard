//! `external_apps` façade. Writes are `pub(crate)`: only a signed-in session
//! (`server::api::external_apps`) creates or changes one — never a pack or an MCP tool (I4, I5).
//!
//! `client_secret` is sealed (AAD `external_apps\0client_secret\0<id>`). On update, `None` keeps
//! the stored secret, so a form that never shows the secret cannot erase it.

use std::sync::Arc;

use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder, Set,
};
use uuid::Uuid;

use crate::config::is_tls_or_loopback;
use crate::entity::external_apps;
use crate::model::{ClientAuth, ExternalApp, LOGIN_APP, Scope, Slug};
use crate::secret::{Aad, Sealed, Secret, SecretBackend};

use super::conn::{Conn, Writes};
use super::{StoreError, db_err, in_scope, in_use_err, parse_slug, parse_url, slug_taken};

fn aad(id: Uuid) -> Aad<'static> {
    Aad {
        table: "external_apps",
        column: "client_secret",
        row_id: id,
    }
}

#[derive(Clone)]
pub struct ExternalAppStore<C = DatabaseConnection> {
    db: C,
    w: Writes,
    secrets: Arc<dyn SecretBackend>,
}

impl<C: Conn> ExternalAppStore<C> {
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

    pub async fn get(&self, scope: Scope, slug: &Slug) -> Result<Option<ExternalApp>, StoreError> {
        let row = external_apps::Entity::find()
            .filter(in_scope(external_apps::Column::OwnerId, scope))
            .filter(external_apps::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("external_app::get"))?;
        match row {
            Some(row) => Ok(Some(self.to_model(row).await?)),
            None => Ok(None),
        }
    }

    pub async fn list(&self, scope: Scope) -> Result<Vec<ExternalApp>, StoreError> {
        let rows = external_apps::Entity::find()
            .filter(in_scope(external_apps::Column::OwnerId, scope))
            .order_by_asc(external_apps::Column::Slug)
            .all(&self.db)
            .await
            .map_err(db_err("external_app::list"))?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(self.to_model(row).await?);
        }
        Ok(out)
    }

    pub(crate) async fn create(&self, app: &ExternalApp) -> Result<(), StoreError> {
        validate(app)?;
        if let Some(existing) = self.scope_of(&app.slug).await? {
            if existing != app.scope {
                return Err(slug_taken("external app", &app.slug));
            }
            return Err(StoreError::Conflict(format!(
                "external app {:?} already exists",
                app.slug.as_str()
            )));
        }
        super::pending_slug::ensure_not_pending(
            &self.db,
            app.scope,
            super::pending_slug::Held::Object("external_app"),
            "external app",
            &app.slug,
        )
        .await?;
        let id = Uuid::new_v4();
        let mut active = to_active_model(app, id, self.w.version_id(app.scope)?);
        active.client_secret = Set(self.seal(id, app.client_secret.as_ref()).await?);
        let txn = self
            .db
            .begin()
            .await
            .map_err(db_err("external_app::create"))?;
        active
            .insert(&txn)
            .await
            .map_err(db_err("external_app::create"))?;
        self.w.bump(&txn, app.scope).await?;
        txn.commit().await.map_err(db_err("external_app::create"))
    }

    pub(crate) async fn update(&self, app: &ExternalApp) -> Result<(), StoreError> {
        validate(app)?;
        let id = self.id_by_slug(app.scope, &app.slug).await?;
        let mut active = to_active_model(app, id, self.w.version_id(app.scope)?);
        if app.client_secret.is_some() {
            active.client_secret = Set(self.seal(id, app.client_secret.as_ref()).await?);
        }
        active.updated_at = Set(Utc::now().into());
        let txn = self
            .db
            .begin()
            .await
            .map_err(db_err("external_app::update"))?;
        active
            .update(&txn)
            .await
            .map_err(db_err("external_app::update"))?;
        self.w.bump(&txn, app.scope).await?;
        txn.commit().await.map_err(db_err("external_app::update"))
    }

    /// Replaces the client secret of an existing app — data of the live row, not of its version
    /// (roadmap 2c, R2c/T7).
    pub(crate) async fn set_client_secret(
        &self,
        scope: Scope,
        slug: &Slug,
        secret: &Secret,
    ) -> Result<(), StoreError> {
        let id = self.id_by_slug(scope, slug).await?;
        external_apps::ActiveModel {
            id: Set(id),
            client_secret: Set(self.seal(id, Some(secret)).await?),
            updated_at: Set(Utc::now().into()),
            ..Default::default()
        }
        .update(&self.db)
        .await
        .map_err(db_err("external_app::set_client_secret"))?;
        Ok(())
    }

    pub(crate) async fn delete(&self, scope: Scope, slug: &Slug) -> Result<(), StoreError> {
        let id = self.id_by_slug(scope, slug).await?;
        let txn = self
            .db
            .begin()
            .await
            .map_err(db_err("external_app::delete"))?;
        external_apps::Entity::delete_by_id(id)
            .exec(&txn)
            .await
            .map_err(in_use_err(
                "external_app::delete",
                format!("external app {:?}", slug.as_str()),
            ))?;
        self.w.bump(&txn, scope).await?;
        txn.commit().await.map_err(db_err("external_app::delete"))
    }

    pub(crate) async fn id_by_slug(&self, scope: Scope, slug: &Slug) -> Result<Uuid, StoreError> {
        match self.row_by_slug(slug).await? {
            Some(row) if Scope::from_owner(row.owner_id) == scope => Ok(row.id),
            _ => Err(StoreError::NotFound),
        }
    }

    /// The app behind a foreign key, whatever its scope (the caller checks the scope rules).
    pub(crate) async fn get_by_id(&self, id: Uuid) -> Result<Option<ExternalApp>, StoreError> {
        let row = external_apps::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(db_err("external_app::get_by_id"))?;
        match row {
            Some(row) => Ok(Some(self.to_model(row).await?)),
            None => Ok(None),
        }
    }

    async fn row_by_slug(&self, slug: &Slug) -> Result<Option<external_apps::Model>, StoreError> {
        external_apps::Entity::find()
            .filter(external_apps::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("external_app::row_by_slug"))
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
            .map_err(|e| StoreError::Internal(format!("sealing a client secret: {e}")))?;
        serde_json::to_value(sealed)
            .map(Some)
            .map_err(|e| StoreError::Internal(format!("encoding a sealed client secret: {e}")))
    }

    async fn to_model(&self, row: external_apps::Model) -> Result<ExternalApp, StoreError> {
        let client_auth = match row.client_auth.as_str() {
            "secret" => ClientAuth::Secret,
            "federated" => ClientAuth::Federated,
            other => {
                return Err(StoreError::Malformed(format!(
                    "external_apps.client_auth: unsupported value {other:?}"
                )));
            }
        };
        if row.kind != "oidc" {
            return Err(StoreError::Malformed(format!(
                "external_apps.kind: unsupported value {:?}",
                row.kind
            )));
        }
        let client_secret = match row.client_secret {
            None => None,
            Some(value) => {
                let sealed: Sealed = serde_json::from_value(value).map_err(|e| {
                    StoreError::Malformed(format!("external_apps.client_secret: {e}"))
                })?;
                Some(
                    self.secrets
                        .open(&aad(row.id), &sealed)
                        .await
                        .map_err(|e| {
                            StoreError::Malformed(format!("external_apps.client_secret: {e}"))
                        })?,
                )
            }
        };
        Ok(ExternalApp {
            scope: Scope::from_owner(row.owner_id),
            slug: parse_slug(&row.slug)?,
            issuer: parse_url(&row.issuer)?,
            client_id: row.client_id,
            client_auth,
            client_secret,
        })
    }
}

fn validate(app: &ExternalApp) -> Result<(), StoreError> {
    if app.slug.as_str() == LOGIN_APP {
        return Err(StoreError::Conflict(format!(
            "external app slug {LOGIN_APP:?} is reserved for the login IdP"
        )));
    }
    if app.client_auth == ClientAuth::Federated && !app.scope.is_space() {
        return Err(StoreError::Conflict(
            "federated client authentication is a space-only setting".into(),
        ));
    }
    if !is_tls_or_loopback(app.issuer.as_str()) {
        return Err(StoreError::Conflict(
            "the issuer must be https (or loopback http)".into(),
        ));
    }
    if app.client_id.trim().is_empty() {
        return Err(StoreError::Conflict("client_id must not be empty".into()));
    }
    Ok(())
}

fn to_active_model(
    app: &ExternalApp,
    id: Uuid,
    version_id: Option<Uuid>,
) -> external_apps::ActiveModel {
    external_apps::ActiveModel {
        id: Set(id),
        version_id: Set(version_id),
        scope_kind: Set(app.scope.kind().as_db().to_owned()),
        owner_id: Set(app.scope.owner_id()),
        slug: Set(app.slug.as_str().to_owned()),
        kind: Set("oidc".to_owned()),
        issuer: Set(app.issuer.as_str().trim_end_matches('/').to_owned()),
        client_id: Set(app.client_id.clone()),
        client_auth: Set(app.client_auth.as_str().to_owned()),
        ..Default::default()
    }
}
