//! The memory change log (issue #65): acknowledging by ids or up to an id (once for everybody),
//! retention deleting only acknowledged changes (and old tombstones no unread change names), the
//! list paged in SQL with the `ids` cap, and an agent's deletion forgetting its memory and log
//! while another agent's stays — a write after it refused `gone`.

use crate::api_support::{self, with_cookie};
use crate::memory_support::{count, delete, live, md, put, space_agent};

use anyhow::Result;
use axum::http::{Method, StatusCode};
use sea_orm::ConnectionTrait;
use serde_json::json;
use uuid::Uuid;

use switchyard::agent::memory::MemoryRefusal;
use switchyard::model::{MemoryAckScope, MemoryAuthor, MemoryWriteOutcome, Scope};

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
    let ids: Vec<i64> = crate::memory_support::changes(&h.stores, &v)
        .await?
        .iter()
        .map(|c| c.id)
        .collect();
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
    let unread = store.unread(None).await?;
    assert_eq!(unread.len(), 1);
    assert_eq!((unread[0].unread, unread[0].conflicts), (1, 0));
    let acked = crate::memory_support::changes(&h.stores, &v).await?;
    assert_eq!(acked[0].acknowledged_by, Some(user));

    let purged = store
        .purge_changes(chrono::Utc::now() + chrono::Duration::days(1))
        .await?;
    assert_eq!(purged, 3, "only acknowledged rows go");
    assert_eq!(
        crate::memory_support::changes(&h.stores, &v).await?.len(),
        1
    );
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
    // A run still writing after the deletion leaves nothing behind.
    let late = put(&h.stores, &live("mem"), "late", None, &md("L", ""), run()).await?;
    assert_eq!(late, MemoryWriteOutcome::Refused(MemoryRefusal::Gone));
    assert_eq!(count(conn, sql, vec!["mem".into()]).await?, 0);
    let unread = h.stores.memory().unread(None).await?;
    assert!(
        unread.iter().all(|u| u.agent.as_str() != "mem"),
        "{unread:?}"
    );
    h.db.teardown().await
}

#[tokio::test]
async fn retention_purges_old_tombstones_no_unread_change_names() -> Result<()> {
    let h = api_support::setup().await?;
    space_agent(&h.stores, h.admin_id, "mem", "raw").await?;
    let v = live("mem");
    for f in ["read", "unread"] {
        put(&h.stores, &v, f, None, &md(f, ""), run()).await?;
        delete(&h.stores, &v, f, Some(1), run()).await?;
    }
    let store = h.stores.memory();
    let read_ids: Vec<i64> = crate::memory_support::changes(&h.stores, &v)
        .await?
        .iter()
        .filter(|c| c.file == "read")
        .map(|c| c.id)
        .collect();
    store
        .ack(
            Scope::Space,
            &v.agent,
            &MemoryAckScope::Ids(read_ids),
            h.admin_id,
        )
        .await?;
    let later = chrono::Utc::now() + chrono::Duration::days(1);
    assert_eq!(
        store
            .purge_tombstones(chrono::Utc::now() - chrono::Duration::days(1))
            .await?,
        0
    );
    assert_eq!(store.purge_tombstones(later).await?, 1);
    assert!(store.get(&v, "read").await?.is_none(), "purged");
    assert!(
        store.get(&v, "unread").await?.is_some(),
        "an unread change names it"
    );
    h.db.teardown().await
}

#[tokio::test]
async fn the_change_log_pages_in_sql_and_caps_acknowledged_ids() -> Result<()> {
    let h = api_support::setup().await?;
    space_agent(&h.stores, h.admin_id, "mem", "raw").await?;
    let v = live("mem");
    for f in ["a", "b", "c", "d", "e"] {
        put(
            &h.stores,
            &v,
            f,
            None,
            &md(&format!("Brief {f}"), ""),
            run(),
        )
        .await?;
    }
    let get = |path: String| {
        let h = &h;
        async move { with_cookie(h, &h.admin_cookie, Method::GET, &path, None).await }
    };
    let base = "/api/agents/mem/memory/changes";
    let (status, page) = get(format!("{base}?sort=file&order=asc&offset=1&limit=2")).await;
    assert_eq!(status, StatusCode::OK, "{page:?}");
    assert_eq!(page["total"], 5);
    let files: Vec<&str> = page["items"]
        .as_array()
        .map(|a| a.iter().filter_map(|i| i["file"].as_str()).collect())
        .unwrap_or_default();
    assert_eq!(files, ["b", "c"]);
    let (_, newest) = get(format!("{base}?limit=1")).await;
    assert_eq!(newest["items"][0]["file"], "e", "newest first by default");
    let (_, found) = get(format!("{base}?q=BRIEF%20c&kind=create&unread=true")).await;
    assert_eq!(
        (found["total"].clone(), found["items"][0]["file"].clone()),
        (json!(1), json!("c"))
    );
    let (_, none) = get(format!("{base}?kind=delete")).await;
    assert_eq!(none["total"], 0);
    let (_, past) = get(format!("{base}?offset=10")).await;
    assert_eq!(
        (past["total"].clone(), past["items"].clone()),
        (json!(5), json!([]))
    );

    let ack = format!("{base}/ack");
    let too_many: Vec<i64> = (1..=501).collect();
    let (status, _) = with_cookie(
        &h,
        &h.admin_cookie,
        Method::POST,
        &ack,
        Some(json!({"ids": too_many})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let at_cap: Vec<i64> = (1..=500).collect();
    let (status, done) = with_cookie(
        &h,
        &h.admin_cookie,
        Method::POST,
        &ack,
        Some(json!({"ids": at_cap})),
    )
    .await;
    assert_eq!(
        (status, done["acknowledged"].clone()),
        (StatusCode::OK, json!(5))
    );
    h.db.teardown().await
}
