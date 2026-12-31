//! Agent memory (issue #65) tests' shared pieces: a minimal agent, writes through the store as a
//! run or a person, and probes of the memory tables.

use anyhow::{Context, Result};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use serde_json::json;
use uuid::Uuid;

use switchyard::agent::AgentSpec;
use switchyard::agent::memory::MemoryLimits;
use switchyard::model::{
    MemoryAuthor, MemoryChange, MemoryChangeQuery, MemoryEdit, MemoryView, MemoryWrite,
    MemoryWriteOutcome, Scope,
};
use switchyard::store::Stores;

use crate::common::versions;
use crate::nested_support::slug;

/// A oneshot agent reaching nothing, on runners labelled `label`.
pub fn spec(label: &str) -> AgentSpec {
    serde_json::from_value(json!({
        "model": "claude-fake",
        "max_budget_usd": 1.0,
        "prompt_template": "remember",
        "output_schema": {},
        "runner": {"labels": [label]},
        "max_duration_ms": 4000,
        "queue_ttl_ms": 5000,
    }))
    .expect("agent spec")
}

/// Approves the space agent `name` (label `label`).
pub async fn space_agent(stores: &Stores, admin: Uuid, name: &str, label: &str) -> Result<()> {
    versions::put(stores, admin, vec![versions::agent(name, &spec(label))]).await
}

pub fn live(name: &str) -> MemoryView {
    MemoryView::live(Scope::Space, slug(name))
}

/// A memory's text.
pub fn md(h1: &str, body: &str) -> String {
    format!("# {h1}\n{body}")
}

pub fn limits() -> MemoryLimits {
    MemoryLimits::default()
}

/// Puts `content` into `file` of `view` from `base`, as `by`.
pub async fn put(
    stores: &Stores,
    view: &MemoryView,
    file: &str,
    base: Option<i64>,
    content: &str,
    by: MemoryAuthor,
) -> Result<MemoryWriteOutcome> {
    let w = MemoryWrite {
        file: file.to_owned(),
        base,
        edit: MemoryEdit::Put(content.to_owned()),
        by,
    };
    Ok(stores.memory().apply(view, &w, limits(), &[]).await?)
}

pub async fn delete(
    stores: &Stores,
    view: &MemoryView,
    file: &str,
    base: Option<i64>,
    by: MemoryAuthor,
) -> Result<MemoryWriteOutcome> {
    let w = MemoryWrite {
        file: file.to_owned(),
        base,
        edit: MemoryEdit::Delete,
        by,
    };
    Ok(stores.memory().apply(view, &w, limits(), &[]).await?)
}

/// The stored version of a write that stored.
pub fn version(o: &MemoryWriteOutcome) -> i64 {
    match o {
        MemoryWriteOutcome::Stored { version, .. } | MemoryWriteOutcome::Deleted { version } => {
            *version
        }
        other => panic!("not stored: {other:?}"),
    }
}

/// `SELECT count(*) AS n …` over the scratch database.
pub async fn count(
    conn: &DatabaseConnection,
    sql: &str,
    values: Vec<sea_orm::Value>,
) -> Result<i64> {
    let row = conn
        .query_one(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            sql,
            values,
        ))
        .await?
        .context("a count")?;
    Ok(row.try_get("", "n")?)
}

/// How many memory rows (files and changes) draft layer `layer` holds.
pub async fn layer_rows(conn: &DatabaseConnection, layer: Uuid) -> Result<i64> {
    Ok(count(
        conn,
        "SELECT count(*) AS n FROM agent_memory_files WHERE layer = $1",
        vec![layer.into()],
    )
    .await?
        + count(
            conn,
            "SELECT count(*) AS n FROM agent_memory_changes WHERE layer = $1",
            vec![layer.into()],
        )
        .await?)
}

/// The pending version of `kind`/`slug`.
pub async fn pending_version(conn: &DatabaseConnection, kind: &str, slug: &str) -> Result<Uuid> {
    let row = conn
        .query_one(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT id FROM versions WHERE kind = $1 AND slug = $2 AND status = 'pending'",
            [kind.into(), slug.into()],
        ))
        .await?
        .with_context(|| format!("no pending {kind} {slug}"))?;
    Ok(row.try_get("", "id")?)
}

/// Every change of `view`'s log, newest first, through the paged query the API uses.
pub async fn changes(stores: &Stores, view: &MemoryView) -> Result<Vec<MemoryChange>> {
    let q = MemoryChangeQuery {
        kinds: Default::default(),
        unread: None,
        terms: Vec::new(),
        by_file: false,
        ascending: false,
        offset: 0,
        limit: 10_000,
        hide_live_before: false,
    };
    Ok(stores.memory().changes_page(view, &q).await?.0)
}
