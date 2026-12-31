//! Authorizations as the expiry report (#66) sees them: metadata only — never the sealed
//! `credential` or `versions.sealed`, so nothing is decrypted. Revoked ones and those without an
//! expiry are left out (they no longer expire).

use chrono::{DateTime, FixedOffset, Utc};
use sea_orm::QueryResult;

use crate::model::Scope;

use super::authorization::AuthorizationStore;
use super::conn::Conn;
use super::stmt;
use super::{StoreError, db_err};

/// An unrevoked authorization with an expiry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorizationExpiry {
    pub slug: String,
    /// `delegated` | `app` | `token`.
    pub kind: String,
    pub scope: Scope,
    pub expires_at: DateTime<Utc>,
    /// A space authorization that exists only as a never-approved draft; its expiry is the
    /// draft's (`versions.expires_at`).
    pub draft: bool,
}

/// The space's authorizations: the live row's kind, expiry and revocation — what the credential
/// in use is and when it ends; never approved, the draft's kind and expiry (the pending
/// version's, unless it is a tombstone, else the approved one's). `ux_versions_pending_slug`
/// keeps one pending row per slug.
const SPACE: &str = "SELECT s.slug, \
            COALESCE(l.kind, COALESCE(p.content, a.content) ->> 'kind') AS kind, \
            CASE WHEN l.id IS NULL THEN p.expires_at ELSE l.expires_at END AS expires_at, \
            a.id IS NULL AS draft \
     FROM (SELECT DISTINCT slug FROM versions \
           WHERE kind = 'authorization' AND status IN ('pending', 'approved')) s \
     LEFT JOIN versions p ON p.kind = 'authorization' AND p.slug = s.slug \
          AND p.status = 'pending' AND NOT p.deleted \
     LEFT JOIN versions a ON a.kind = 'authorization' AND a.slug = s.slug \
          AND a.status = 'approved' AND NOT a.deleted \
     LEFT JOIN authorizations l ON l.owner_id IS NULL AND l.slug = s.slug \
     WHERE (p.id IS NOT NULL OR a.id IS NOT NULL) AND l.revoked_at IS NULL \
       AND (CASE WHEN l.id IS NULL THEN p.expires_at ELSE l.expires_at END) IS NOT NULL \
     ORDER BY s.slug";

const PERSONAL: &str = "SELECT slug, kind, expires_at, false AS draft FROM authorizations \
     WHERE owner_id = $1 AND revoked_at IS NULL AND expires_at IS NOT NULL ORDER BY slug";

impl<C: Conn> AuthorizationStore<C> {
    /// `scope`'s expiring authorizations, in one query.
    pub async fn expiring(&self, scope: Scope) -> Result<Vec<AuthorizationExpiry>, StoreError> {
        let ctx = "authorization::expiring";
        let statement = match scope {
            Scope::Space => stmt(SPACE, vec![]),
            Scope::User(owner) => stmt(PERSONAL, vec![owner.into()]),
        };
        let rows = self.db.query_all(statement).await.map_err(db_err(ctx))?;
        rows.iter().map(|r| row(r, scope, ctx)).collect()
    }
}

fn row(
    r: &QueryResult,
    scope: Scope,
    ctx: &'static str,
) -> Result<AuthorizationExpiry, StoreError> {
    let kind: Option<String> = r.try_get("", "kind").map_err(db_err(ctx))?;
    Ok(AuthorizationExpiry {
        slug: r.try_get("", "slug").map_err(db_err(ctx))?,
        kind: kind
            .ok_or_else(|| StoreError::Malformed("authorization version without kind".into()))?,
        scope,
        expires_at: r
            .try_get::<DateTime<FixedOffset>>("", "expires_at")
            .map_err(db_err(ctx))?
            .with_timezone(&Utc),
        draft: r.try_get("", "draft").map_err(db_err(ctx))?,
    })
}
