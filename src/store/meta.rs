//! `meta` façade — a generic key/value table whose one load-bearing row is
//! `definitions_generation`, the counter [`crate::resolve`]'s plan cache is keyed
//! on. Every write path in this module that changes a definition (a service, auth
//! provider, api_call, script or endpoint — never a tag, which no plan reads) bumps this counter
//! in the same transaction as its own write, so a cached `EndpointPlan` invalidates the moment
//! anything it was built from changes.
//!
//! A second counter, `space_definitions_generation` (#88), moves with it on every write except a
//! personal one: the space never uses anything personal, so what is cached of the space alone
//! (the Errors section's broken state) outlives personal writes.

use sea_orm::sea_query::{Expr, OnConflict};
use sea_orm::{ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter, Set};

use crate::entity::meta;

use super::{StoreError, db_err};

pub const DEFINITIONS_GENERATION_KEY: &str = "definitions_generation";
pub const SPACE_GENERATION_KEY: &str = "space_definitions_generation";

#[derive(Clone)]
pub struct MetaStore {
    db: DatabaseConnection,
}

impl MetaStore {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// The current generation. Absent row (a fresh, unmigrated-by-any-write database) reads
    /// as `0`, so the first bump always produces `1`.
    pub async fn definitions_generation(&self) -> Result<u64, StoreError> {
        Self::read_generation(&self.db).await
    }

    /// The space's generation: it moves on every bump but a personal write's.
    pub async fn space_generation(&self) -> Result<u64, StoreError> {
        read_counter(&self.db, SPACE_GENERATION_KEY).await
    }

    /// Bumps both counters by 1 over this store's own connection, for a caller that isn't
    /// already inside a transaction.
    pub async fn bump_definitions_generation(&self) -> Result<u64, StoreError> {
        Self::bump_generation_in(&self.db).await
    }

    /// Reads the counter over any connection, including a caller's open transaction.
    pub(crate) async fn read_generation<C: ConnectionTrait>(conn: &C) -> Result<u64, StoreError> {
        read_counter(conn, DEFINITIONS_GENERATION_KEY).await
    }

    /// Bumps both counters by 1 over a caller-supplied connection, so a definition write and
    /// its generation bump commit atomically as one transaction; the new definitions generation.
    pub(crate) async fn bump_generation_in<C: ConnectionTrait>(
        conn: &C,
    ) -> Result<u64, StoreError> {
        // `definitions_generation` first, as a personal bump takes it alone: every transaction
        // locks the two rows in the same order, so concurrent bumps never deadlock.
        let generation = bump_counter(conn, DEFINITIONS_GENERATION_KEY).await?;
        bump_counter(conn, SPACE_GENERATION_KEY).await?;
        Ok(generation)
    }

    /// Bumps the definitions generation alone: a write that changes nothing the space reads.
    pub(crate) async fn bump_personal_generation_in<C: ConnectionTrait>(
        conn: &C,
    ) -> Result<u64, StoreError> {
        bump_counter(conn, DEFINITIONS_GENERATION_KEY).await
    }
}

async fn read_counter<C: ConnectionTrait>(conn: &C, key: &str) -> Result<u64, StoreError> {
    let row = meta::Entity::find()
        .filter(meta::Column::Key.eq(key))
        .one(conn)
        .await
        .map_err(db_err("meta::read_counter"))?;
    match row {
        Some(r) => r
            .value
            .parse::<u64>()
            .map_err(|e| StoreError::Malformed(format!("meta.{key}: {e}"))),
        None => Ok(0),
    }
}

/// One statement, so concurrent bumps each count: a read-then-write would lose one when two
/// writers read the same value.
async fn bump_counter<C: ConnectionTrait>(conn: &C, key: &str) -> Result<u64, StoreError> {
    let row = meta::ActiveModel {
        key: Set(key.to_owned()),
        value: Set("1".to_owned()),
    };
    let bumped = meta::Entity::insert(row)
        .on_conflict(
            OnConflict::column(meta::Column::Key)
                .value(
                    meta::Column::Value,
                    Expr::cust("(meta.value::bigint + 1)::text"),
                )
                .to_owned(),
        )
        .exec_with_returning(conn)
        .await
        .map_err(db_err("meta::bump_counter"))?;
    bumped
        .value
        .parse::<u64>()
        .map_err(|e| StoreError::Malformed(format!("meta.{key}: {e}")))
}
