//! `auth_providers` façade. Write methods are `pub(crate)`: the only caller is the signed-in
//! session route `server::api::auth_providers` (I5) — `pack::import` never touches providers and
//! no MCP tool reaches them.
//!
//! A stored credential is sealed with the [`Keyring`] (AAD `auth_providers\0credential_value\0
//! <id>`) on the way in and opened on the way out; the column never holds plaintext. An env-key
//! credential is a space-only source (identity §3), checked here as well as on write.
//!
//! The DB `kind` CHECK allows `header`, `bearer` and `oauth2_client_credentials`; `header` and
//! `bearer` both fold into [`AuthKind::StaticHeader`] on read and `header` is always written back
//! — a deliberate, lossy mapping.

use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder, Set,
    TransactionTrait,
};
use uuid::Uuid;

use crate::entity::auth_providers;
use crate::model::{AuthKind, AuthProvider, CredentialSource, Scope, Slug};
use std::sync::Arc;

use crate::secret::{Aad, Keyring, Sealed};

use super::meta::MetaStore;
use super::{
    ServiceStore, StoreError, db_err, in_scope, json_string_array, parse_origin, parse_slug,
    slug_taken, strings_to_json,
};

#[derive(Clone)]
pub struct AuthProviderStore {
    db: DatabaseConnection,
    keyring: Arc<Keyring>,
}

/// The AAD binding a stored credential to its own row (identity §8).
fn credential_aad(id: Uuid) -> Aad<'static> {
    Aad {
        table: "auth_providers",
        column: "credential_value",
        row_id: id,
    }
}

impl AuthProviderStore {
    pub fn new(db: DatabaseConnection, keyring: Arc<Keyring>) -> Self {
        Self { db, keyring }
    }

    /// Which scope holds `slug`, if any — slugs are unique per kind across every scope, so this
    /// is the one lookup that needs no scope. Authorization starts here.
    pub async fn scope_of(&self, slug: &Slug) -> Result<Option<Scope>, StoreError> {
        Ok(auth_providers::Entity::find()
            .filter(auth_providers::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("auth_providers::scope_of"))?
            .map(|row| Scope::from_owner(row.owner_id)))
    }

    pub async fn get(
        &self,
        scope: Scope,
        service_slug: &Slug,
        slug: &Slug,
    ) -> Result<Option<AuthProvider>, StoreError> {
        let service_id = match self.services().id_by_slug(scope, service_slug).await {
            Ok(id) => id,
            Err(StoreError::NotFound) => return Ok(None),
            Err(e) => return Err(e),
        };
        let row = auth_providers::Entity::find()
            .filter(in_scope(auth_providers::Column::OwnerId, scope))
            .filter(auth_providers::Column::ServiceId.eq(service_id))
            .filter(auth_providers::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("auth_provider::get"))?;
        row.map(|r| to_model(r, service_slug.clone(), &self.keyring))
            .transpose()
    }

    /// The one provider bound to `service_slug`, if any — `service_id` is `UNIQUE`
    /// (`ux_auth_providers_service`), so this can never find more than one row. This is how an
    /// api_call's auth is resolved now that it names no provider of its own: by its service,
    /// not by a slug it carries (see `runtime::dispatch::AuthProviders::load`,
    /// `resolve::auth_bind::assert_bound`).
    pub async fn get_for_service(
        &self,
        scope: Scope,
        service_slug: &Slug,
    ) -> Result<Option<AuthProvider>, StoreError> {
        let service_id = match self.services().id_by_slug(scope, service_slug).await {
            Ok(id) => id,
            Err(StoreError::NotFound) => return Ok(None),
            Err(e) => return Err(e),
        };
        let row = auth_providers::Entity::find()
            .filter(in_scope(auth_providers::Column::OwnerId, scope))
            .filter(auth_providers::Column::ServiceId.eq(service_id))
            .one(&self.db)
            .await
            .map_err(db_err("auth_provider::get_for_service"))?;
        row.map(|r| to_model(r, service_slug.clone(), &self.keyring))
            .transpose()
    }

    pub async fn list_for_service(
        &self,
        scope: Scope,
        service_slug: &Slug,
    ) -> Result<Vec<AuthProvider>, StoreError> {
        let service_id = self.services().id_by_slug(scope, service_slug).await?;
        let rows = auth_providers::Entity::find()
            .filter(in_scope(auth_providers::Column::OwnerId, scope))
            .filter(auth_providers::Column::ServiceId.eq(service_id))
            .order_by_asc(auth_providers::Column::Slug)
            .all(&self.db)
            .await
            .map_err(db_err("auth_provider::list_for_service"))?;
        rows.into_iter()
            .map(|r| to_model(r, service_slug.clone(), &self.keyring))
            .collect()
    }

    /// Every auth provider across every service `scope` owns — a read, so (unlike
    /// `create`/`update`/`delete`) not gated by I5; `server::api`'s `GET /api/auth_providers` is
    /// this method's caller. Not paginated, matching `ApiCallStore::list_all`'s own reasoning:
    /// the definition set is operator-curated, not user-generated data.
    pub async fn list_all(&self, scope: Scope) -> Result<Vec<AuthProvider>, StoreError> {
        let mut out = Vec::new();
        for svc in self.services().list(scope).await? {
            out.extend(self.list_for_service(scope, &svc.slug).await?);
        }
        Ok(out)
    }

    /// I5: a human (a signed-in session request handled by `server::api::auth_providers`) is the
    /// only caller that may bind a credential to an origin — see this module's own doc for why
    /// that's true structurally, not just by convention. `provider.scope` must already equal
    /// the owner of `provider.service_slug`'s service — resolving the service scoped to that same
    /// owner is what enforces "cannot attach a credential to someone else's service" rather than
    /// merely documenting it.
    pub(crate) async fn create(&self, provider: &AuthProvider) -> Result<(), StoreError> {
        check_env_key_scope(provider)?;
        let service_id = self
            .services()
            .id_by_slug(provider.scope, &provider.service_slug)
            .await?;
        if let Some(existing) = self.scope_of(&provider.slug).await? {
            if existing != provider.scope {
                return Err(slug_taken("auth provider", &provider.slug));
            }
            return Err(StoreError::Conflict(format!(
                "auth provider {:?} already exists on service {:?}",
                provider.slug.as_str(),
                provider.service_slug.as_str()
            )));
        }
        // A service has at most one auth provider (`ux_auth_providers_service`) — checked here
        // for a friendly `Conflict` message; the unique index is the authoritative backstop
        // against a race, not the primary way this is reported.
        if self
            .get_for_service(provider.scope, &provider.service_slug)
            .await?
            .is_some()
        {
            return Err(StoreError::Conflict(format!(
                "service {:?} already has an auth provider; a service may have at most one",
                provider.service_slug.as_str()
            )));
        }
        let txn = self
            .db
            .begin()
            .await
            .map_err(db_err("auth_provider::create"))?;
        to_active_model(provider, Uuid::new_v4(), service_id, &self.keyring)?
            .insert(&txn)
            .await
            .map_err(db_err("auth_provider::create"))?;
        MetaStore::bump_generation_in(&txn).await?;
        txn.commit().await.map_err(db_err("auth_provider::create"))
    }

    pub(crate) async fn update(&self, provider: &AuthProvider) -> Result<(), StoreError> {
        check_env_key_scope(provider)?;
        let service_id = self
            .services()
            .id_by_slug(provider.scope, &provider.service_slug)
            .await?;
        let id = self
            .id_by_slug(provider.scope, &provider.service_slug, &provider.slug)
            .await?;
        let txn = self
            .db
            .begin()
            .await
            .map_err(db_err("auth_provider::update"))?;
        let mut active = to_active_model(provider, id, service_id, &self.keyring)?;
        active.updated_at = Set(Utc::now().into());
        active
            .update(&txn)
            .await
            .map_err(db_err("auth_provider::update"))?;
        MetaStore::bump_generation_in(&txn).await?;
        txn.commit().await.map_err(db_err("auth_provider::update"))
    }

    pub(crate) async fn delete(
        &self,
        scope: Scope,
        service_slug: &Slug,
        slug: &Slug,
    ) -> Result<(), StoreError> {
        let id = self.id_by_slug(scope, service_slug, slug).await?;
        let txn = self
            .db
            .begin()
            .await
            .map_err(db_err("auth_provider::delete"))?;
        auth_providers::Entity::delete_by_id(id)
            .exec(&txn)
            .await
            .map_err(db_err("auth_provider::delete"))?;
        MetaStore::bump_generation_in(&txn).await?;
        txn.commit().await.map_err(db_err("auth_provider::delete"))
    }

    pub(crate) async fn id_by_slug(
        &self,
        scope: Scope,
        service_slug: &Slug,
        slug: &Slug,
    ) -> Result<Uuid, StoreError> {
        let service_id = self.services().id_by_slug(scope, service_slug).await?;
        auth_providers::Entity::find()
            .filter(in_scope(auth_providers::Column::OwnerId, scope))
            .filter(auth_providers::Column::ServiceId.eq(service_id))
            .filter(auth_providers::Column::Slug.eq(slug.as_str()))
            .one(&self.db)
            .await
            .map_err(db_err("auth_provider::id_by_slug"))?
            .map(|r| r.id)
            .ok_or(StoreError::NotFound)
    }

    fn services(&self) -> ServiceStore {
        ServiceStore::new(self.db.clone())
    }
}

/// A bare auth-provider slug's primary key within `scope` — `store::endpoint` resolves its
/// `auth_providers` set through this. Restricting to the endpoint's own scope is what keeps an
/// endpoint from binding a provider outside it.
pub(crate) async fn provider_id_in_scope(
    db: &DatabaseConnection,
    scope: Scope,
    slug: &Slug,
) -> Result<Uuid, StoreError> {
    auth_providers::Entity::find()
        .filter(in_scope(auth_providers::Column::OwnerId, scope))
        .filter(auth_providers::Column::Slug.eq(slug.as_str()))
        .one(db)
        .await
        .map_err(db_err("auth_provider::provider_id_in_scope"))?
        .map(|r| r.id)
        .ok_or(StoreError::NotFound)
}

/// An auth provider's slug from its primary key (`endpoint_auth_providers` → `Slug`).
pub(crate) async fn provider_slug_by_id(
    db: &DatabaseConnection,
    id: Uuid,
) -> Result<Slug, StoreError> {
    let row = auth_providers::Entity::find_by_id(id)
        .one(db)
        .await
        .map_err(db_err("auth_provider::provider_slug_by_id"))?
        .ok_or(StoreError::NotFound)?;
    parse_slug(&row.slug)
}

/// A process-wide env var is the space's credential source; a user never uses it (identity §3),
/// so a personal provider must store its own value.
fn check_env_key_scope(provider: &AuthProvider) -> Result<(), StoreError> {
    if matches!(provider.credential, CredentialSource::Env(_)) && !provider.scope.is_space() {
        return Err(StoreError::Conflict(format!(
            "auth provider {:?}: a credential env var is a space-only source; a personal \
             provider stores its own value",
            provider.slug.as_str()
        )));
    }
    Ok(())
}

fn to_active_model(
    provider: &AuthProvider,
    id: Uuid,
    service_id: Uuid,
    keyring: &Keyring,
) -> Result<auth_providers::ActiveModel, StoreError> {
    let kind = match provider.kind {
        AuthKind::StaticHeader => "header",
        AuthKind::OAuth2ClientCredentials => "oauth2_client_credentials",
    };
    let credential_value =
        match &provider.credential {
            CredentialSource::Env(_) | CredentialSource::Stored(None) => None,
            CredentialSource::Stored(Some(value)) => {
                let sealed = keyring
                    .seal(&credential_aad(id), value)
                    .map_err(|e| StoreError::Internal(format!("sealing a credential: {e}")))?;
                Some(serde_json::to_value(sealed).map_err(|e| {
                    StoreError::Internal(format!("encoding a sealed credential: {e}"))
                })?)
            }
        };
    Ok(auth_providers::ActiveModel {
        id: Set(id),
        scope_kind: Set(provider.scope.kind().as_db().to_owned()),
        owner_id: Set(provider.scope.owner_id()),
        service_id: Set(service_id),
        slug: Set(provider.slug.as_str().to_owned()),
        kind: Set(kind.to_owned()),
        credential_env_key: Set(match &provider.credential {
            CredentialSource::Env(key) => Some(key.clone()),
            CredentialSource::Stored(_) => None,
        }),
        credential_value: Set(credential_value),
        header_name: Set(Some(provider.header_name.clone())),
        value_template: Set(Some(provider.value_template.clone())),
        scopes: Set(Some(strings_to_json(&provider.scopes))),
        token_url: Set(provider.token_url.as_ref().map(|u| u.to_string())),
        bound_origin: Set(provider.bound_origin.to_string()),
        ..Default::default()
    })
}

fn to_model(
    row: auth_providers::Model,
    service_slug: Slug,
    keyring: &Keyring,
) -> Result<AuthProvider, StoreError> {
    let kind = match row.kind.as_str() {
        "header" | "bearer" => AuthKind::StaticHeader,
        "oauth2_client_credentials" => AuthKind::OAuth2ClientCredentials,
        other => {
            return Err(StoreError::Malformed(format!(
                "auth_providers.kind: unrecognised value {other:?}"
            )));
        }
    };
    let header_name = row.header_name.ok_or_else(|| {
        StoreError::Malformed("auth_providers.header_name is required but was NULL".into())
    })?;
    let value_template = row.value_template.ok_or_else(|| {
        StoreError::Malformed("auth_providers.value_template is required but was NULL".into())
    })?;
    let scopes = match row.scopes {
        Some(v) => json_string_array(&v, "auth_providers.scopes")?,
        None => Vec::new(),
    };
    let token_url = row.token_url.as_deref().map(super::parse_url).transpose()?;

    Ok(AuthProvider {
        scope: Scope::from_owner(row.owner_id),
        slug: parse_slug(&row.slug)?,
        service_slug,
        kind,
        credential: match (row.credential_env_key, row.credential_value) {
            // An env key wins if somehow both are present: it is the only one of the two that
            // can't have been written by this store's own `to_active_model`, so a row carrying
            // both predates or sidesteps it and the safer reading is "still env-backed".
            (Some(key), _) => CredentialSource::Env(key),
            (None, None) => CredentialSource::Stored(None),
            (None, Some(value)) => {
                let sealed: Sealed = serde_json::from_value(value).map_err(|e| {
                    StoreError::Malformed(format!("auth_providers.credential_value: {e}"))
                })?;
                let secret = keyring
                    .open(&credential_aad(row.id), &sealed)
                    .map_err(|e| {
                        StoreError::Malformed(format!("auth_providers.credential_value: {e}"))
                    })?;
                CredentialSource::Stored(Some(secret))
            }
        },
        header_name,
        value_template,
        scopes,
        token_url,
        bound_origin: parse_origin(&row.bound_origin)?,
    })
}

// I5's write path (`create`/`update`/`delete`) is `pub(crate)`, so an integration test under
// `tests/` cannot reach it; these unit tests are the only place it gets exercised.
#[cfg(test)]
#[path = "auth_provider_tests.rs"]
mod tests;
