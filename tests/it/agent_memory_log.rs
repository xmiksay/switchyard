//! The memory change log (issue #65): acknowledging by ids or up to an id (once for everybody),
//! retention deleting only acknowledged changes, and an agent's deletion forgetting its memory
//! and log while another agent's stays.

use crate::api_support;
use crate::memory_support::{count, live, md, put, space_agent};

use anyhow::Result;
use sea_orm::ConnectionTrait;
use uuid::Uuid;

use switchyard::model::{MemoryAckScope, MemoryAuthor, Scope};

fn run() -> MemoryAuthor {
    MemoryAuthor::Run(Uuid::new_v4())
}

#[tokio::test]
async fn acknowledging_and_retention_keep_unread_changes() -> Result<()> {
    let h = api_support::setup().await?;
    space_agent(&h.stores, h.admin_id, "mem", "raw").await?;
    let v = live("mem");
    for f in ["a", "b", "c", "d"] {
        put(&h.stores, &v, f, None, &md(f, ""), run()).await?;
    }
    let store = h.stores.memory();
    let ids: Vec<i64> = store.changes(&v).await?.iter().map(|c| c.id).collect();
    let agent = v.agent.clone();
    let user = h.admin_id;
    assert_eq!(
        store
            .ack(
                Scope::Space,
                &agent,
                &MemoryAckScope::Ids(vec![ids[0]]),
                user
            )
            .await?,
        1
    );
    assert_eq!(
        store
            .ack(
                Scope::Space,
                &agent,
                &MemoryAckScope::Ids(vec![ids[0]]),
                user
            )
            .await?,
        0,
        "already read counts nothing"
    );
    // Through `b`: `a` and `b`, the unread ones up to it.
    assert_eq!(
        store
            .ack(Scope::Space, &agent, &MemoryAckScope::Through(ids[2]), user)
            .await?,
        2
    );
    assert_eq!(store.unread_count(&v).await?, 1);
    let unread = store.unread().await?;
    assert_eq!(unread.len(), 1);
    assert_eq!((unread[0].unread, unread[0].conflicts), (1, 0));
    let acked = store.changes(&v).await?;
    assert_eq!(acked[0].acknowledged_by, Some(user));

    let purged = store
        .purge_changes(chrono::Utc::now() + chrono::Duration::days(1))
        .await?;
    assert_eq!(purged, 3, "only acknowledged rows go");
    assert_eq!(store.changes(&v).await?.len(), 1);
    h.db.teardown().await
}

#[tokio::test]
async fn deleting_the_agent_forgets_its_memory() -> Result<()> {
    let h = api_support::setup().await?;
    space_agent(&h.stores, h.admin_id, "mem", "raw").await?;
    space_agent(&h.stores, h.admin_id, "keep", "raw").await?;
    put(&h.stores, &live("mem"), "notes", None, &md("N", ""), run()).await?;
    put(&h.stores, &live("keep"), "notes", None, &md("N", ""), run()).await?;
    let conn = &h.db.conn;
    let sql = "SELECT count(*) AS n FROM agent_memory_files WHERE agent_slug = $1";
    assert_eq!(count(conn, sql, vec!["mem".into()]).await?, 1);
    conn.execute_unprepared("DELETE FROM agents WHERE slug = 'mem'")
        .await?;
    assert_eq!(count(conn, sql, vec!["mem".into()]).await?, 0);
    let changes = "SELECT count(*) AS n FROM agent_memory_changes WHERE agent_slug = $1";
    assert_eq!(count(conn, changes, vec!["mem".into()]).await?, 0);
    assert_eq!(
        count(conn, sql, vec!["keep".into()]).await?,
        1,
        "another agent's stays"
    );
    h.db.teardown().await
}
