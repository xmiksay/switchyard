//! `service_tokens` façade — long-lived MCP bearer tokens. [`ServiceTokenStore::mint`]
//! returns the plaintext exactly once; only `sha256(token)` and an 8-char display prefix are
//! ever persisted. [`ServiceTokenStore::resolve`] is the only path that turns a caller-
//! presented token back into a record, and it rejects a revoked or expired one outright
//! rather than returning it with a flag a caller might forget to check.
//!
//! **Endpoint grants** (`service_token_endpoints`, `migration::m0005_endpoints`): a token
//! minted with an empty endpoint set can reach every endpoint (the permissive default,
//! equivalent to a GitHub classic PAT); a non-empty set restricts it to exactly those,
//! like a fine-grained one. [`ServiceTokenRecord::endpoints`] carries that set as `Slug`s —
//! empty means unrestricted, the same "empty = all" convention the wire contract
//! (`server::api::tokens`) uses, so no separate `Option`/enum is needed anywhere this value
//! travels. Enforcing the restriction at request time is `server::auth::authenticate_bearer`'s
//! job (it reads `resolve`'s output), not this module's.

use std::collections::BTreeSet;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use rand::RngCore;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, IntoActiveModel, QueryFilter,
    QueryOrder, Set, TransactionTrait,
};
use uuid::Uuid;

use crate::entity::{service_token_endpoints, service_tokens};
use crate::model::Slug;

use super::endpoint::EndpointStore;
use super::{StoreError, db_err, sha256_hex};

/// A freshly minted token. `plaintext` exists only in this struct — it is never stored, and
/// this is the only place in the crate it is ever produced. Its `Debug` is hand-written to
/// redact it (#61).
#[derive(Clone)]
pub struct MintedServiceToken {
    pub record: ServiceTokenRecord,
    pub plaintext: String,
}

impl std::fmt::Debug for MintedServiceToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Destructured so a new field fails to compile here until it is printed or redacted.
        let Self {
            record,
            plaintext: _,
        } = self;
        f.debug_struct("MintedServiceToken")
            .field("record", record)
            .field("plaintext", &"<redacted>")
            .finish()
    }
}

/// Never carries `token_hash`: [`ServiceTokenStore::list_for_owner`] must not be able to leak
/// anything secret-adjacent, even a hash, so the type it returns simply has nowhere to put one.
///
/// No `scopes` any more: it used to hold `"mcp"` or `"admin"`, but the admin/non-admin
/// distinction is gone (see `server::identity`'s module doc), which left exactly one possible
/// value — a column that can only ever hold one value encodes nothing, so it was dropped
/// (`migration::m0001_init`) rather than kept as a decoration. A resolved, unrevoked,
/// unexpired service token may call tools over `/mcp`, restricted to `endpoints` when that set
/// is non-empty; that's the only rule left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceTokenRecord {
    pub id: Uuid,
    pub token_prefix: String,
    /// `None`: a space system token (roadmap 2d) — no person, exactly [`Self::endpoints`].
    pub owner_id: Option<Uuid>,
    /// The admin who issued a space token.
    pub issued_by: Option<Uuid>,
    pub label: String,
    pub last_used_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    /// Whether this token is confined to [`Self::endpoints`].
    ///
    /// Deliberately not inferred from `endpoints.is_empty()`. Deleting an endpoint cascades its
    /// grant rows away, so a token granted exactly one endpoint would otherwise silently become
    /// unrestricted the moment that endpoint was deleted — a privilege escalation triggered by an
    /// unrelated edit. A restricted token whose grants have all disappeared can reach nothing,
    /// which is the safe reading.
    pub restricted: bool,
    /// Endpoint slugs this token may reach, meaningful only when [`Self::restricted`].
    pub endpoints: BTreeSet<Slug>,
    /// Whether this token was minted for bare `POST /mcp` (`server::mcp::control`, the
    /// definition-authoring factory) — an explicit capability, `false` by default. A token is
    /// either this (its owner's full rights) or [`Self::restricted`], never both; read it through
    /// [`Self::reaches_control_plane`].
    pub control_plane: bool,
}

/// Why [`ServiceTokenStore::mint`] refuses `control_plane` together with endpoint grants.
pub const CONTROL_PLANE_WITH_GRANTS: &str =
    "a control-plane token has its owner's full rights and takes no endpoint grants";

impl ServiceTokenRecord {
    /// A row holding both `control_plane` and `restricted` cannot be minted any more, but an
    /// older one might exist: it stays a restricted token and never reaches the control plane.
    pub fn reaches_control_plane(&self) -> bool {
        self.control_plane && !self.restricted
    }
}

#[derive(Clone)]
pub struct ServiceTokenStore {
    pub(super) db: DatabaseConnection,
}

impl ServiceTokenStore {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// Mints a token restricted to `endpoints` (empty = every endpoint) or a `control_plane` one
    /// (see [`ServiceTokenRecord::control_plane`]) — both at once is [`StoreError::Conflict`]
    /// ([`CONTROL_PLANE_WITH_GRANTS`]). An unknown
    /// slug in `endpoints` is [`StoreError::Conflict`] — a definer/caller error the DB schema
    /// can't itself catch (there is nothing to insert an FK-valid row against) — rather than a
    /// raw foreign-key violation or a silently-dropped grant.
    pub async fn mint(
        &self,
        owner_id: Uuid,
        label: String,
        expires_at: Option<DateTime<Utc>>,
        endpoints: BTreeSet<Slug>,
        control_plane: bool,
    ) -> Result<MintedServiceToken, StoreError> {
        if control_plane && !endpoints.is_empty() {
            return Err(StoreError::Conflict(CONTROL_PLANE_WITH_GRANTS.to_owned()));
        }
        let plaintext = generate_plaintext();
        let id = Uuid::new_v4();
        let endpoint_ids = self.resolve_endpoint_ids(owner_id, &endpoints).await?;

        let txn = self
            .db
            .begin()
            .await
            .map_err(db_err("service_token::mint"))?;
        service_tokens::ActiveModel {
            id: Set(id),
            token_hash: Set(sha256_hex(plaintext.as_bytes())),
            token_prefix: Set(display_prefix(&plaintext)),
            scope_kind: Set("user".to_owned()),
            owner_id: Set(Some(owner_id)),
            issued_by: Set(None),
            label: Set(label),
            // Recorded at mint time from what the caller asked for, so it survives the grant rows
            // being cascaded away by an endpoint deletion.
            restricted: Set(!endpoints.is_empty()),
            control_plane: Set(control_plane),
            last_used_at: Set(None),
            expires_at: Set(expires_at.map(Into::into)),
            revoked_at: Set(None),
            ..Default::default()
        }
        .insert(&txn)
        .await
        .map_err(db_err("service_token::mint"))?;
        for endpoint_id in &endpoint_ids {
            service_token_endpoints::ActiveModel {
                service_token_id: Set(id),
                endpoint_id: Set(*endpoint_id),
            }
            .insert(&txn)
            .await
            .map_err(db_err("service_token::mint"))?;
        }
        txn.commit().await.map_err(db_err("service_token::mint"))?;

        let record = self
            .get_by_id(id)
            .await?
            .ok_or_else(|| StoreError::Internal("service token disappeared after insert".into()))?;
        Ok(MintedServiceToken { record, plaintext })
    }

    /// Resolves a caller-presented plaintext token by its hash. `Ok(None)` for "no such
    /// token", "revoked" and "expired" alike — a caller must not be able to distinguish
    /// those from this method's return shape (that distinction belongs in an audit log, not
    /// in the auth decision). Bumps `last_used_at` on every successful resolution.
    pub async fn resolve(&self, plaintext: &str) -> Result<Option<ServiceTokenRecord>, StoreError> {
        let hash = sha256_hex(plaintext.as_bytes());
        let Some(row) = service_tokens::Entity::find()
            .filter(service_tokens::Column::TokenHash.eq(hash))
            .one(&self.db)
            .await
            .map_err(db_err("service_token::resolve"))?
        else {
            return Ok(None);
        };
        if row.revoked_at.is_some() {
            return Ok(None);
        }
        if let Some(expires_at) = row.expires_at
            && expires_at.with_timezone(&Utc) <= Utc::now()
        {
            return Ok(None);
        }

        let now = Utc::now();
        let id = row.id;
        let mut active = row.clone().into_active_model();
        active.last_used_at = Set(Some(now.into()));
        active
            .update(&self.db)
            .await
            .map_err(db_err("service_token::resolve"))?;

        let endpoints = self.load_endpoint_grants(id).await?;
        let mut record = to_model(row, endpoints);
        record.last_used_at = Some(now);
        Ok(Some(record))
    }

    pub async fn list_for_owner(
        &self,
        owner_id: Uuid,
    ) -> Result<Vec<ServiceTokenRecord>, StoreError> {
        let rows = service_tokens::Entity::find()
            .filter(service_tokens::Column::OwnerId.eq(owner_id))
            .order_by_asc(service_tokens::Column::CreatedAt)
            .all(&self.db)
            .await
            .map_err(db_err("service_token::list_for_owner"))?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let endpoints = self.load_endpoint_grants(row.id).await?;
            out.push(to_model(row, endpoints));
        }
        Ok(out)
    }

    pub async fn revoke(&self, id: Uuid) -> Result<(), StoreError> {
        let row = service_tokens::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(db_err("service_token::revoke"))?
            .ok_or(StoreError::NotFound)?;
        let mut active = row.into_active_model();
        active.revoked_at = Set(Some(Utc::now().into()));
        active
            .update(&self.db)
            .await
            .map_err(db_err("service_token::revoke"))?;
        Ok(())
    }

    pub async fn get_by_id(&self, id: Uuid) -> Result<Option<ServiceTokenRecord>, StoreError> {
        let Some(row) = service_tokens::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(db_err("service_token::get_by_id"))?
        else {
            return Ok(None);
        };
        let endpoints = self.load_endpoint_grants(id).await?;
        Ok(Some(to_model(row, endpoints)))
    }

    pub(super) async fn load_endpoint_grants(
        &self,
        token_id: Uuid,
    ) -> Result<BTreeSet<Slug>, StoreError> {
        let rows = service_token_endpoints::Entity::find()
            .filter(service_token_endpoints::Column::ServiceTokenId.eq(token_id))
            .all(&self.db)
            .await
            .map_err(db_err("service_token::load_endpoint_grants"))?;
        let mut out = BTreeSet::new();
        for row in rows {
            out.insert(EndpointStore::slug_by_id(&self.db, row.endpoint_id).await?);
        }
        Ok(out)
    }

    async fn resolve_endpoint_ids(
        &self,
        owner_id: Uuid,
        slugs: &BTreeSet<Slug>,
    ) -> Result<BTreeSet<Uuid>, StoreError> {
        let mut ids = BTreeSet::new();
        for slug in slugs {
            let id = EndpointStore::id_visible_to(&self.db, owner_id, slug)
                .await
                .map_err(|e| match e {
                    StoreError::NotFound => {
                        StoreError::Conflict(format!("unknown endpoint {:?}", slug.as_str()))
                    }
                    other => other,
                })?;
            ids.insert(id);
        }
        Ok(ids)
    }
}

/// High-entropy plaintext generator shared with `store::oauth` (client secrets and
/// authorization codes are the same "server-generated, sha256-at-rest" shape as a service
/// token).
pub(crate) fn generate_plaintext() -> String {
    let mut raw = [0u8; 32];
    rand::rng().fill_bytes(&mut raw);
    URL_SAFE_NO_PAD.encode(raw)
}

pub(super) fn display_prefix(plaintext: &str) -> String {
    plaintext.chars().take(8).collect()
}

pub(super) fn to_model(
    row: service_tokens::Model,
    endpoints: BTreeSet<Slug>,
) -> ServiceTokenRecord {
    ServiceTokenRecord {
        id: row.id,
        token_prefix: row.token_prefix,
        owner_id: row.owner_id,
        issued_by: row.issued_by,
        label: row.label,
        last_used_at: row.last_used_at.map(|d| d.with_timezone(&Utc)),
        expires_at: row.expires_at.map(|d| d.with_timezone(&Utc)),
        revoked_at: row.revoked_at.map(|d| d.with_timezone(&Utc)),
        created_at: row.created_at.with_timezone(&Utc),
        restricted: row.restricted,
        endpoints,
        control_plane: row.control_plane,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_prefix_never_reveals_the_full_token() {
        let plaintext = generate_plaintext();
        assert_eq!(display_prefix(&plaintext).len(), 8);
        assert_ne!(display_prefix(&plaintext), plaintext);
    }

    #[test]
    fn debug_redacts_the_plaintext() {
        let plaintext = generate_plaintext();
        let minted = MintedServiceToken {
            record: record(false, false),
            plaintext: plaintext.clone(),
        };
        let shown = format!("{minted:?}");
        assert!(!shown.contains(&plaintext), "{shown}");
        assert!(shown.contains("<redacted>"), "{shown}");
    }

    #[test]
    fn generated_tokens_are_unique() {
        assert_ne!(generate_plaintext(), generate_plaintext());
    }

    fn record(control_plane: bool, restricted: bool) -> ServiceTokenRecord {
        ServiceTokenRecord {
            id: Uuid::nil(),
            token_prefix: String::new(),
            owner_id: None,
            issued_by: None,
            label: String::new(),
            last_used_at: None,
            expires_at: None,
            revoked_at: None,
            created_at: Utc::now(),
            restricted,
            endpoints: BTreeSet::new(),
            control_plane,
        }
    }

    #[test]
    fn only_an_unrestricted_control_plane_token_reaches_the_control_plane() {
        assert!(record(true, false).reaches_control_plane());
        assert!(!record(true, true).reaches_control_plane(), "a legacy row");
        assert!(!record(false, false).reaches_control_plane());
        assert!(!record(false, true).reaches_control_plane());
    }
}
