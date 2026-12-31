//! `runners` façade (roadmap Fáze 6): registration hands out the token exactly once
//! (`sy_runner_` + 32 random bytes, base64url); only `sha256(token)` and a display prefix are
//! stored (R6/T2). A token renewed over the WebSocket is pending until the runner acks it; until
//! then both work (Rozhodnutí 6/O3).

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use sea_orm::sea_query::Expr;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, ConnectionTrait, DatabaseBackend, DatabaseConnection,
    EntityTrait, QueryFilter, QueryOrder, Set, Statement,
};
use uuid::Uuid;

use crate::entity::runners;
use crate::model::runner::RefusedHello;
use crate::model::{Runner, Scope};

use super::service_token::{display_prefix, generate_plaintext};
use super::{StoreError, db_err, in_scope, sha256_hex};

/// Every runner token starts with this, so a leaked one is recognisable.
pub const RUNNER_TOKEN_PREFIX: &str = "sy_runner_";

#[derive(Clone)]
pub struct RunnerStore {
    db: DatabaseConnection,
}

/// A runner a presented token belongs to.
#[derive(Debug, Clone)]
pub struct ResolvedRunner {
    pub runner: Runner,
    /// The token was the pending (renewed, not yet acked) one.
    pub pending: bool,
}

fn new_token() -> String {
    format!("{RUNNER_TOKEN_PREFIX}{}", generate_plaintext())
}

impl RunnerStore {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// Registers a runner and returns it with its token — the only time the token is readable.
    pub async fn create(
        &self,
        name: &str,
        scope: Scope,
        labels: &BTreeSet<String>,
        created_by: Option<Uuid>,
        token_ttl: std::time::Duration,
    ) -> Result<(Runner, String), StoreError> {
        let token = new_token();
        let id = Uuid::new_v4();
        let expires = Utc::now()
            + chrono::Duration::from_std(token_ttl)
                .map_err(|e| StoreError::Internal(e.to_string()))?;
        let row = runners::ActiveModel {
            id: Set(id),
            name: Set(name.to_owned()),
            scope_kind: Set(scope.kind().as_db().to_owned()),
            owner_id: Set(scope.owner_id()),
            kind: Set("daemon".to_owned()),
            labels: Set(serde_json::json!(labels)),
            token_hash: Set(Some(sha256_hex(token.as_bytes()))),
            token_prefix: Set(display_prefix(&token[RUNNER_TOKEN_PREFIX.len()..])),
            token_expires_at: Set(Some(expires.into())),
            created_by: Set(created_by),
            ..Default::default()
        }
        .insert(&self.db)
        .await
        .map_err(|e| match e.sql_err() {
            Some(sea_orm::SqlErr::UniqueConstraintViolation(_)) => {
                StoreError::Conflict(format!("runner {name:?} already exists"))
            }
            _ => db_err("runner::create")(e),
        })?;
        Ok((to_model(row)?, token))
    }

    pub async fn list(&self, scope: Scope) -> Result<Vec<Runner>, StoreError> {
        runners::Entity::find()
            .filter(in_scope(runners::Column::OwnerId, scope))
            .order_by_asc(runners::Column::Name)
            .all(&self.db)
            .await
            .map_err(db_err("runner::list"))?
            .into_iter()
            .map(to_model)
            .collect()
    }

    pub async fn get(&self, id: Uuid) -> Result<Option<Runner>, StoreError> {
        runners::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(db_err("runner::get"))?
            .map(to_model)
            .transpose()
    }

    pub async fn update(
        &self,
        id: Uuid,
        name: &str,
        labels: &BTreeSet<String>,
    ) -> Result<(), StoreError> {
        let res = runners::Entity::update_many()
            .col_expr(runners::Column::Name, Expr::value(name))
            .col_expr(
                runners::Column::Labels,
                Expr::value(serde_json::json!(labels)),
            )
            .col_expr(runners::Column::UpdatedAt, Expr::current_timestamp().into())
            .filter(runners::Column::Id.eq(id))
            .exec(&self.db)
            .await
            .map_err(|e| match e.sql_err() {
                Some(sea_orm::SqlErr::UniqueConstraintViolation(_)) => {
                    StoreError::Conflict(format!("runner {name:?} already exists"))
                }
                _ => db_err("runner::update")(e),
            })?;
        if res.rows_affected == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub async fn revoke(&self, id: Uuid) -> Result<(), StoreError> {
        runners::Entity::update_many()
            .col_expr(runners::Column::RevokedAt, Expr::current_timestamp().into())
            .filter(runners::Column::Id.eq(id))
            .filter(runners::Column::RevokedAt.is_null())
            .exec(&self.db)
            .await
            .map_err(db_err("runner::revoke"))?;
        Ok(())
    }

    pub async fn delete(&self, id: Uuid) -> Result<(), StoreError> {
        runners::Entity::delete_by_id(id)
            .exec(&self.db)
            .await
            .map_err(db_err("runner::delete"))?;
        Ok(())
    }

    /// The usable (not revoked, not expired) runner `token` belongs to.
    pub async fn resolve(&self, token: &str) -> Result<Option<ResolvedRunner>, StoreError> {
        if !token.starts_with(RUNNER_TOKEN_PREFIX) {
            return Ok(None);
        }
        let hash = sha256_hex(token.as_bytes());
        let Some(row) = runners::Entity::find()
            .filter(
                runners::Column::TokenHash
                    .eq(hash.clone())
                    .or(runners::Column::PendingTokenHash.eq(hash.clone())),
            )
            .one(&self.db)
            .await
            .map_err(db_err("runner::resolve"))?
        else {
            return Ok(None);
        };
        let pending = row.token_hash.as_deref() != Some(hash.as_str());
        let expires = if pending {
            row.pending_token_expires_at
        } else {
            row.token_expires_at
        };
        let now = Utc::now();
        if row.revoked_at.is_some() || expires.is_some_and(|e| e.with_timezone(&Utc) <= now) {
            return Ok(None);
        }
        Ok(Some(ResolvedRunner {
            runner: to_model(row)?,
            pending,
        }))
    }

    /// The k8s pool's system row (Fáze 9): made if missing — space, no token, no labels — and
    /// returned as it is (a revoked one stays revoked until it is deleted).
    pub async fn ensure_k8s_pool(&self) -> Result<Runner, StoreError> {
        self.db
            .execute(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "INSERT INTO runners (name, scope_kind, kind, labels, token_prefix) \
                 VALUES ($1, 'space', 'k8s', '[]', '') \
                 ON CONFLICT (kind) WHERE kind = 'k8s' DO NOTHING",
                [crate::model::runner::K8S_POOL_NAME.into()],
            ))
            .await
            .map_err(|e| match e.sql_err() {
                Some(sea_orm::SqlErr::UniqueConstraintViolation(_)) => StoreError::Conflict(
                    "a daemon runner is named k8s: rename it so the k8s pool can take its name"
                        .into(),
                ),
                _ => db_err("runner::ensure_k8s_pool")(e),
            })?;
        let row = runners::Entity::find()
            .filter(runners::Column::Kind.eq("k8s"))
            .one(&self.db)
            .await
            .map_err(db_err("runner::ensure_k8s_pool"))?
            .ok_or(StoreError::NotFound)?;
        to_model(row)
    }

    /// Records an accepted `hello` (and that the runner was seen); a refusal recorded before
    /// is cleared.
    pub async fn hello(&self, id: Uuid, hello: serde_json::Value) -> Result<(), StoreError> {
        runners::Entity::update_many()
            .col_expr(runners::Column::LastHello, Expr::value(hello))
            .col_expr(
                runners::Column::LastSeenAt,
                Expr::current_timestamp().into(),
            )
            .col_expr(
                runners::Column::RefusedProtocol,
                Expr::value(Option::<i32>::None),
            )
            .col_expr(
                runners::Column::RefusedAt,
                Expr::value(Option::<sea_orm::prelude::DateTimeWithTimeZone>::None),
            )
            .filter(runners::Column::Id.eq(id))
            .exec(&self.db)
            .await
            .map_err(db_err("runner::hello"))?;
        Ok(())
    }

    /// Records a `hello` refused for its `protocol` (#88), until an accepted one clears it. A
    /// repeat at the same protocol writes nothing: `refused_at` keeps the first refusal, and an
    /// outdated daemon's reconnect loop costs no write per attempt.
    pub async fn refused_hello(&self, id: Uuid, protocol: u32) -> Result<(), StoreError> {
        let protocol = i32::try_from(protocol).unwrap_or(i32::MAX);
        runners::Entity::update_many()
            .col_expr(runners::Column::RefusedProtocol, Expr::value(protocol))
            .col_expr(runners::Column::RefusedAt, Expr::current_timestamp().into())
            .filter(runners::Column::Id.eq(id))
            // `IS DISTINCT FROM`: NULL (never refused) differs too.
            .filter(
                Condition::any()
                    .add(runners::Column::RefusedProtocol.is_null())
                    .add(runners::Column::RefusedProtocol.ne(protocol)),
            )
            .exec(&self.db)
            .await
            .map_err(db_err("runner::refused_hello"))?;
        Ok(())
    }

    pub async fn seen(&self, id: Uuid) -> Result<(), StoreError> {
        runners::Entity::update_many()
            .col_expr(
                runners::Column::LastSeenAt,
                Expr::current_timestamp().into(),
            )
            .filter(runners::Column::Id.eq(id))
            .exec(&self.db)
            .await
            .map_err(db_err("runner::seen"))?;
        Ok(())
    }

    /// Mints a renewed token as pending (valid beside the current one until acked).
    pub async fn renew(
        &self,
        id: Uuid,
        token_ttl: std::time::Duration,
    ) -> Result<(String, DateTime<Utc>), StoreError> {
        let token = new_token();
        let expires = Utc::now()
            + chrono::Duration::from_std(token_ttl)
                .map_err(|e| StoreError::Internal(e.to_string()))?;
        runners::Entity::update_many()
            .col_expr(
                runners::Column::PendingTokenHash,
                Expr::value(sha256_hex(token.as_bytes())),
            )
            .col_expr(
                runners::Column::PendingTokenExpiresAt,
                Expr::value(Some(expires)),
            )
            // The newest token's prefix: what the runner will hold once it acks.
            .col_expr(
                runners::Column::TokenPrefix,
                Expr::value(display_prefix(&token[RUNNER_TOKEN_PREFIX.len()..])),
            )
            .filter(runners::Column::Id.eq(id))
            .exec(&self.db)
            .await
            .map_err(db_err("runner::renew"))?;
        Ok((token, expires))
    }

    /// The runner stored its renewed token: it becomes the only one.
    pub async fn promote(&self, id: Uuid) -> Result<bool, StoreError> {
        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "UPDATE runners SET token_hash = pending_token_hash, \
                   token_expires_at = pending_token_expires_at, \
                   pending_token_hash = NULL, pending_token_expires_at = NULL, \
                   updated_at = now() \
                 WHERE id = $1 AND pending_token_hash IS NOT NULL",
                [id.into()],
            ))
            .await
            .map_err(db_err("runner::promote"))?;
        Ok(res.rows_affected() > 0)
    }
}

fn to_model(row: runners::Model) -> Result<Runner, StoreError> {
    let labels: BTreeSet<String> = serde_json::from_value(row.labels)
        .map_err(|e| StoreError::Malformed(format!("runners.labels: {e}")))?;
    Ok(Runner {
        id: row.id,
        name: row.name,
        scope: Scope::from_owner(row.owner_id),
        labels,
        token_prefix: row.token_prefix,
        token_expires_at: row.token_expires_at.map(|d| d.with_timezone(&Utc)),
        revoked_at: row.revoked_at.map(|d| d.with_timezone(&Utc)),
        created_at: row.created_at.with_timezone(&Utc),
        last_seen_at: row.last_seen_at.map(|d| d.with_timezone(&Utc)),
        last_hello: row.last_hello,
        k8s: row.kind == "k8s",
        refused: match (row.refused_protocol, row.refused_at) {
            (Some(protocol), Some(at)) => Some(RefusedHello {
                protocol: protocol.unsigned_abs(),
                at: at.with_timezone(&Utc),
            }),
            _ => None,
        },
    })
}
