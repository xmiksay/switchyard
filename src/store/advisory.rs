//! The two-key transaction-level advisory lock every store takes the same way: a fixed `class`
//! per use (so no two uses collide) and `hashtext(key)` for the object it serialises. The
//! single-key form (`db::run_migrations_locked`, `version::lock_drafts`) never shares a key with
//! it — Postgres keeps the one-key and two-key spaces apart.

use sea_orm::ConnectionTrait;

use super::state_sql::stmt;
use super::{StoreError, db_err};

/// Takes `(class, hashtext(key))` until the transaction `txn` ends; on a pool connection it would
/// be released at once, so every caller passes a transaction.
pub(super) async fn xact_lock(
    txn: &impl ConnectionTrait,
    class: i32,
    key: &str,
    ctx: &'static str,
) -> Result<(), StoreError> {
    txn.execute(stmt(
        "SELECT pg_advisory_xact_lock($1, hashtext($2))",
        vec![class.into(), key.into()],
    ))
    .await
    .map_err(db_err(ctx))?;
    Ok(())
}
