//! A user's MCP client connections as the expiry report (#66) sees them: one per (client, MCP
//! grant), expiring when its newest live refresh-token family does. A family's live row is its
//! one unrevoked pair (rotation revokes the presented row); it dies at the earlier of that row's
//! `refresh_expires_at` and the family's absolute lifetime from its first issuance
//! (`ABSOLUTE_FAMILY_TTL_DAYS`, `oauth_redeem`). Only metadata — never a hash.

use chrono::{DateTime, FixedOffset, Utc};
use uuid::Uuid;

use super::oauth::OauthStore;
use super::state_sql::stmt;
use super::{StoreError, db_err};

/// One OAuth client acting for a user, and when it must sign in again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OauthConnection {
    pub client_id: Uuid,
    pub client_name: String,
    /// The MCP grant it delegates through (`DELETE /api/grants/{id}` revokes it), if any.
    pub grant_id: Option<Uuid>,
    pub expires_at: DateTime<Utc>,
}

impl OauthStore {
    /// `user_id`'s connections with a refresh token; `family_ttl_days` is the absolute family
    /// lifetime. An expired one is listed only when it expired after `expired_since` (`None`: no
    /// bound). Retention (`SessionStore::purge_idle_mcp`) deletes an MCP grant, and with it its
    /// tokens (`ON DELETE CASCADE`), once none of them has had a live refresh or access token for
    /// an hour; a connection without a grant is deleted only with its user's tokens
    /// (`user disable`) or its client, and cannot be revoked from the UI — without the bound a
    /// long-gone client would stay on the report for good.
    ///
    /// One pass over the user's rows (`ix_oauth_tokens_user_family`, m0023): the window gives each
    /// row its family's first issuance, sorted by the index already.
    pub async fn connections(
        &self,
        user_id: Uuid,
        family_ttl_days: i32,
        expired_since: Option<DateTime<Utc>>,
    ) -> Result<Vec<OauthConnection>, StoreError> {
        let ctx = "oauth::connections";
        let rows = sea_orm::ConnectionTrait::query_all(
            &self.db,
            stmt(
                "SELECT t.client_id, c.client_name, t.grant_id, \
                        MAX(LEAST(t.refresh_expires_at, \
                                  t.started + make_interval(days => $2))) AS expires_at \
                 FROM (SELECT client_id, grant_id, revoked, refresh_expires_at, \
                              MIN(created_at) OVER (PARTITION BY family_id) AS started \
                       FROM oauth_tokens WHERE user_id = $1) t \
                 JOIN oauth_clients c ON c.id = t.client_id \
                 WHERE NOT t.revoked AND t.refresh_expires_at IS NOT NULL \
                 GROUP BY t.client_id, c.client_name, t.grant_id \
                 HAVING $3::timestamptz IS NULL \
                     OR MAX(LEAST(t.refresh_expires_at, \
                                  t.started + make_interval(days => $2))) > $3 \
                 ORDER BY expires_at, t.client_id, t.grant_id",
                vec![user_id.into(), family_ttl_days.into(), expired_since.into()],
            ),
        )
        .await
        .map_err(db_err(ctx))?;
        rows.iter()
            .map(|r| {
                Ok(OauthConnection {
                    client_id: r.try_get("", "client_id").map_err(db_err(ctx))?,
                    client_name: r.try_get("", "client_name").map_err(db_err(ctx))?,
                    grant_id: r.try_get("", "grant_id").map_err(db_err(ctx))?,
                    expires_at: r
                        .try_get::<DateTime<FixedOffset>>("", "expires_at")
                        .map_err(db_err(ctx))?
                        .with_timezone(&Utc),
                })
            })
            .collect()
    }
}
