//! The `authorizations` row → model mapping, split out of `authorization.rs` to keep both files
//! under the line cap.

use chrono::{DateTime, Utc};
use sea_orm::{ConnectionTrait, EntityTrait};

use crate::entity::{authorizations, external_apps};
use crate::model::{Authorization, AuthorizationKind, CredentialPlacement, DelegatedFlow, Scope};
use crate::secret::{Sealed, SecretBackend};

use super::authorization::{StoredAuthorization, aad};
use super::{StoreError, db_err, parse_slug};

pub(super) async fn to_stored(
    db: &impl ConnectionTrait,
    secrets: &dyn SecretBackend,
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
                .one(db)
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
            let sealed: Sealed = serde_json::from_value(value)
                .map_err(|e| StoreError::Malformed(format!("authorizations.credential: {e}")))?;
            Some(
                secrets.open(&aad(row.id), &sealed).await.map_err(|e| {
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
            placement: CredentialPlacement::parse(&row.placement).ok_or_else(|| {
                StoreError::Malformed(format!("authorizations.placement {:?}", row.placement))
            })?,
            expires_at: row.expires_at.map(|t| t.with_timezone(&Utc)),
            revoked_at: row
                .revoked_at
                .map(|t: sea_orm::prelude::DateTimeWithTimeZone| DateTime::<Utc>::from(t)),
        },
    })
}
