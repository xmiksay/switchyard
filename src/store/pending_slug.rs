//! Slugs are unique per kind across every scope (R2c/T8) — including a space object that exists only
//! as a pending version. Without this a personal create could take the slug of a space draft,
//! leaving a change set that can never be approved and an object only its squatter could free.

use sea_orm::Statement;

use crate::model::{Scope, Slug};

use super::conn::Conn;
use super::{StoreError, db_err, slug_taken};

/// What a personal create is about to take.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Held {
    /// A versioned kind (`versions.kind`).
    Object(&'static str),
    /// An api_call: versioned inside its service's content (`api_calls` keyed by slug).
    ApiCall,
}

/// [`StoreError::Conflict`] when a personal create of `slug` would take the slug of a pending
/// space version. Space writes come from versioning itself, which checks its own heads.
pub(crate) async fn ensure_not_pending<C: Conn>(
    db: &C,
    scope: Scope,
    held: Held,
    label: &str,
    slug: &Slug,
) -> Result<(), StoreError> {
    if scope == Scope::Space {
        return Ok(());
    }
    let backend = db.get_database_backend();
    let stmt = match held {
        Held::Object(kind) => Statement::from_sql_and_values(
            backend,
            "SELECT 1 FROM versions WHERE kind = $1 AND slug = $2 AND status = 'pending' \
             AND NOT deleted LIMIT 1",
            [kind.into(), slug.as_str().into()],
        ),
        Held::ApiCall => Statement::from_sql_and_values(
            backend,
            "SELECT 1 FROM versions WHERE kind = 'service' AND status = 'pending' \
             AND NOT deleted AND jsonb_exists(content -> 'api_calls', $1) LIMIT 1",
            [slug.as_str().into()],
        ),
    };
    let found = db
        .query_one(stmt)
        .await
        .map_err(db_err("pending_slug::ensure_not_pending"))?;
    match found {
        Some(_) => Err(slug_taken(label, slug)),
        None => Ok(()),
    }
}
