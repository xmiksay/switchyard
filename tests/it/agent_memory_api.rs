//! An agent's memory over `/api` (issue #65): every route's shape, a person's stale write
//! `409 memory_conflict` and a refused file `422 <reason>`, the change log under the list
//! contract, acknowledging, `/api/memory/unread`, and the Errors section's conflict item, gone
//! after a person saves the file. Rights: `agent_memory_rights`.

use crate::memory_support::{live, md, put, space_agent};
use crate::nested_support::{self, World};

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};
use uuid::Uuid;

use switchyard::model::MemoryAuthor;

async fn as_(
    w: &World,
    cookie: &str,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    w.json(method, path, None, Some(cookie), body).await
}

fn run() -> MemoryAuthor {
    MemoryAuthor::Run(Uuid::new_v4())
}

#[tokio::test]
async fn every_route_and_its_refusals() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    space_agent(&w.stores, w.admin_id, "mem", "raw").await?;
    let admin = w.admin_cookie.clone();
    let base = "/api/agents/mem/memory";

    let (status, empty) = as_(&w, &admin, Method::GET, base, None).await;
    assert_eq!(status, StatusCode::OK, "{empty:?}");
    assert_eq!(empty["files"], json!([]));
    assert_eq!(
        empty["limits"],
        json!({"max_files": 10, "max_bytes": 131072})
    );
    assert_eq!(
        (empty["can_write"].clone(), empty["unread"].clone()),
        (json!(true), json!(0))
    );
    assert!(
        empty["index"]
            .as_str()
            .unwrap_or_default()
            .contains("(no memories yet)")
    );

    let file = format!("{base}/files/notes");
    let body = |content: &str, base: Value| Some(json!({"content": content, "base_version": base}));
    let (status, made) = as_(
        &w,
        &admin,
        Method::PUT,
        &file,
        body(&md("Notes", "one"), Value::Null),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made:?}");
    assert_eq!(
        (made["version"].clone(), made["content"].clone()),
        (json!(1), json!(md("Notes", "one")))
    );
    assert_eq!(
        made["updated_by"],
        json!({"kind": "user", "user_id": w.admin_id})
    );
    let (status, stale) = as_(
        &w,
        &admin,
        Method::PUT,
        &file,
        body(&md("Notes", "x"), Value::Null),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        (stale["error"].clone(), stale["current_version"].clone()),
        (json!("memory_conflict"), json!(1))
    );
    let (status, bad) = as_(&w, &admin, Method::PUT, &file, body("no brief", json!(1))).await;
    assert_eq!(
        (status, bad["error"].clone()),
        (StatusCode::UNPROCESSABLE_ENTITY, json!("bad_h1"))
    );
    let (status, bad) = as_(
        &w,
        &admin,
        Method::PUT,
        &format!("{base}/files/Bad"),
        body(&md("B", ""), Value::Null),
    )
    .await;
    assert_eq!(
        (status, bad["error"].clone()),
        (StatusCode::UNPROCESSABLE_ENTITY, json!("bad_slug"))
    );
    let layered = format!("{file}?layer={}", Uuid::new_v4());
    let (status, _) = as_(
        &w,
        &admin,
        Method::PUT,
        &layered,
        body(&md("N", ""), json!(1)),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, got) = as_(&w, &admin, Method::GET, &file, None).await;
    assert_eq!(
        (status, got["content"].clone()),
        (StatusCode::OK, json!(md("Notes", "one")))
    );
    let (status, _) = as_(&w, &admin, Method::GET, &format!("{base}/files/nope"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Two runs merge into a conflict: an Errors item until a person saves the file.
    put(
        &w.stores,
        &live("mem"),
        "notes",
        Some(1),
        &md("Notes", "run A"),
        run(),
    )
    .await?;
    put(
        &w.stores,
        &live("mem"),
        "notes",
        Some(1),
        &md("Notes", "run B"),
        run(),
    )
    .await?;
    let errors = "/api/errors/state?kind=agent_memory";
    let (status, items) = as_(&w, &admin, Method::GET, errors, None).await;
    assert_eq!(status, StatusCode::OK, "{items:?}");
    assert_eq!(items["total"], 1, "{items:?}");
    let item = &items["items"][0];
    assert_eq!(
        (
            item["name"].clone(),
            item["key"].clone(),
            item["code"].clone()
        ),
        (
            json!("mem/notes.md"),
            json!("mem"),
            json!("memory_conflict")
        )
    );
    let (_, count) = as_(&w, &admin, Method::GET, "/api/errors/count", None).await;
    let badge = count["kinds"]["agent"]["state"].as_u64().unwrap_or(0);
    assert!(badge >= 1, "{count:?}");
    // The agents badge links to `?target=agent`: it lists what the badge counts, the conflict too.
    let (_, by_target) = as_(
        &w,
        &admin,
        Method::GET,
        "/api/errors/state?target=agent",
        None,
    )
    .await;
    assert_eq!(by_target["total"], badge, "{by_target:?}");
    assert!(
        by_target["items"]
            .as_array()
            .is_some_and(|i| i.iter().any(|i| i["kind"] == "agent_memory")),
        "{by_target:?}"
    );
    let (status, saved) = as_(
        &w,
        &admin,
        Method::PUT,
        &file,
        body(&md("Notes", "resolved"), json!(3)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved:?}");
    assert_eq!(
        (saved["version"].clone(), saved["conflict"].clone()),
        (json!(4), json!(false))
    );
    let (_, items) = as_(&w, &admin, Method::GET, errors, None).await;
    assert_eq!(items["total"], 0, "{items:?}");

    // The log: four changes, the runs' two unread, the person's own read by them.
    let changes = format!("{base}/changes");
    let (status, log) = as_(&w, &admin, Method::GET, &changes, None).await;
    assert_eq!(status, StatusCode::OK, "{log:?}");
    assert_eq!(log["total"], 4);
    let kinds: Vec<&str> = log["items"]
        .as_array()
        .context("items")?
        .iter()
        .filter_map(|i| i["kind"].as_str())
        .collect();
    assert_eq!(kinds, ["update", "conflict", "update", "create"]);
    let (_, unread) = as_(
        &w,
        &admin,
        Method::GET,
        &format!("{changes}?unread=true"),
        None,
    )
    .await;
    assert_eq!(unread["total"], 2, "{unread:?}");
    let (_, conflicts) = as_(
        &w,
        &admin,
        Method::GET,
        &format!("{changes}?kind=conflict&q=notes"),
        None,
    )
    .await;
    assert_eq!(conflicts["total"], 1);
    let (status, _) = as_(&w, &admin, Method::GET, &format!("{changes}?nope=1"), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let id = conflicts["items"][0]["id"].as_i64().context("id")?;
    let (status, one) = as_(&w, &admin, Method::GET, &format!("{changes}/{id}"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        one["after"]
            .as_str()
            .unwrap_or_default()
            .contains("<<<<<<< stored"),
        "{one:?}"
    );
    assert_eq!(one["before"], json!(md("Notes", "run A")));

    let (status, all) = as_(&w, &admin, Method::GET, "/api/memory/unread", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (all["total"].clone(), all["agents"][0]["slug"].clone()),
        (json!(2), json!("mem"))
    );
    let ack = format!("{changes}/ack");
    let (status, _) = as_(&w, &admin, Method::POST, &ack, Some(json!({}))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, done) = as_(&w, &admin, Method::POST, &ack, Some(json!({"ids": [id]}))).await;
    assert_eq!((status, done), (StatusCode::OK, json!({"acknowledged": 1})));
    let newest = log["items"][0]["id"].as_i64().context("id")?;
    let (_, done) = as_(
        &w,
        &admin,
        Method::POST,
        &ack,
        Some(json!({"through_id": newest})),
    )
    .await;
    assert_eq!(done, json!({"acknowledged": 1}));
    let (_, all) = as_(&w, &admin, Method::GET, "/api/memory/unread", None).await;
    assert_eq!(all, json!({"total": 0, "conflicts": 0, "agents": []}));
    let (_, acked) = as_(&w, &admin, Method::GET, &format!("{changes}/{id}"), None).await;
    assert_eq!(acked["acknowledged"]["by"], json!(w.admin_id));

    let (status, _) = as_(&w, &admin, Method::DELETE, &file, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "base_version is required");
    let (status, stale) = as_(
        &w,
        &admin,
        Method::DELETE,
        &format!("{file}?base_version=1"),
        None,
    )
    .await;
    assert_eq!(
        (status, stale["current_version"].clone()),
        (StatusCode::CONFLICT, json!(4))
    );
    let (status, _) = as_(
        &w,
        &admin,
        Method::DELETE,
        &format!("{file}?base_version=4"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, after) = as_(&w, &admin, Method::GET, base, None).await;
    assert_eq!(after["files"], json!([]));
    w.db.teardown().await
}
