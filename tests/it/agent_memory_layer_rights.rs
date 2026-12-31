//! Which draft layer a request may name (issue #65): only the agent's own pending version or one
//! whose draft runs wrote into its memory — any other pending version is `404` over `/api` and
//! the MCP control plane, so it cannot put its name over the live memory — and the live files a
//! layer reads through to only for whoever may read the live memory. A layer's changes are never
//! unread, in the change log's `unread` facet too.

use crate::common::versions;
use crate::cp_world::{call, token};
use crate::memory_support::{live, md, pending_version, put, space_agent, spec};
use crate::nested_support::{self, World, slug};

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};
use uuid::Uuid;

use switchyard::model::{DraftLayer, MemoryAuthor, MemoryView, Scope};

async fn as_(w: &World, cookie: &str, path: &str) -> (StatusCode, Value) {
    w.json(Method::GET, path, None, Some(cookie), None).await
}

fn run() -> MemoryAuthor {
    MemoryAuthor::Run(Uuid::new_v4())
}

fn layer_of(agent: &str, version: Uuid, author: Uuid) -> MemoryView {
    MemoryView {
        scope: Scope::Space,
        agent: slug(agent),
        layer: Some(DraftLayer {
            version,
            author: Some(author),
        }),
    }
}

fn files(overview: &Value) -> Vec<String> {
    overview["files"]
        .as_array()
        .map(|f| {
            f.iter()
                .filter_map(|f| f["file"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn an_unrelated_pending_version_names_no_layer() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    space_agent(&w.stores, w.admin_id, "ops", "raw").await?;
    put(
        &w.stores,
        &live("ops"),
        "secret",
        None,
        &md("S", "live"),
        run(),
    )
    .await?;
    // A claim-less editor drafts something else entirely: its version id is no layer of `ops`.
    let (editor_id, editor) = w.cookie(&["member", "editor"]).await?;
    versions::propose(
        &w.stores,
        editor_id,
        vec![versions::agent("other", &spec("raw"))],
    )
    .await?;
    let unrelated = pending_version(&w.db.conn, "agent", "other").await?;
    let base = "/api/agents/ops/memory";
    for path in [
        format!("{base}?layer={unrelated}"),
        format!("{base}/files/secret?layer={unrelated}"),
        format!("{base}/changes?layer={unrelated}"),
    ] {
        let (status, body) = as_(&w, &editor, &path).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {body:?}");
    }

    // Over MCP: the same refusal.
    let (tok_user, tok) = token(&w, &["member", "editor"]).await?;
    versions::propose(
        &w.stores,
        tok_user,
        vec![versions::agent("third", &spec("raw"))],
    )
    .await?;
    let theirs = pending_version(&w.db.conn, "agent", "third").await?;
    for (tool, args) in [
        (
            "agent.memory.list",
            json!({"agent": "ops", "layer": theirs}),
        ),
        (
            "agent.memory.get",
            json!({"agent": "ops", "file": "secret", "layer": theirs}),
        ),
    ] {
        let (err, out) = call(&w, &tok, tool, args).await;
        assert!(
            err && out.to_string().contains("not found"),
            "{tool}: {out}"
        );
    }

    // Once a draft run of that draft wrote into `ops`'s memory, the layer is `ops`'s too — its
    // own files only, never the live ones under it.
    let view = layer_of("ops", unrelated, editor_id);
    put(&w.stores, &view, "mine", None, &md("M", "draft"), run()).await?;
    let (status, seen) = as_(&w, &editor, &format!("{base}?layer={unrelated}")).await;
    assert_eq!(status, StatusCode::OK, "{seen:?}");
    assert_eq!(files(&seen), ["mine"], "{seen:?}");
    let index = seen["index"].as_str().unwrap_or_default();
    assert!(
        index.contains("mine.md") && !index.contains("secret"),
        "{index}"
    );
    assert_eq!(
        seen["usage"],
        json!({"files": 1, "bytes": md("M", "draft").len()})
    );
    let (status, _) = as_(
        &w,
        &editor,
        &format!("{base}/files/secret?layer={unrelated}"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "the live file under the layer"
    );
    let (status, mine) = as_(&w, &editor, &format!("{base}/files/mine?layer={unrelated}")).await;
    assert_eq!(
        (status, mine["content"].clone()),
        (StatusCode::OK, json!(md("M", "draft")))
    );
    // An admin may read the live memory: the layer reads through for them.
    let (_, all) = as_(&w, &w.admin_cookie, &format!("{base}?layer={unrelated}")).await;
    assert_eq!(files(&all), ["mine", "secret"], "{all:?}");
    w.db.teardown().await
}

#[tokio::test]
async fn the_agents_own_draft_shows_the_live_files_only_to_live_readers() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    space_agent(&w.stores, w.admin_id, "ops", "raw").await?;
    put(
        &w.stores,
        &live("ops"),
        "secret",
        None,
        &md("S", "live"),
        run(),
    )
    .await?;
    let (editor_id, editor) = w.cookie(&["member", "editor"]).await?;
    let mut changed = serde_json::to_value(spec("raw"))?;
    changed["description"] = json!("draft");
    let (status, made) = w
        .json(
            Method::PUT,
            "/api/agents/ops",
            None,
            Some(&editor),
            Some(changed),
        )
        .await;
    assert!(status.is_success(), "{made:?}");
    let own = pending_version(&w.db.conn, "agent", "ops").await?;
    let at = format!("/api/agents/ops/memory?layer={own}");
    // Before any draft run: the editor's own draft's layer, empty for them.
    let (status, seen) = as_(&w, &editor, &at).await;
    assert_eq!(status, StatusCode::OK, "{seen:?}");
    assert!(files(&seen).is_empty(), "{seen:?}");
    put(
        &w.stores,
        &layer_of("ops", own, editor_id),
        "draft",
        None,
        &md("D", "x"),
        run(),
    )
    .await?;
    let (_, seen) = as_(&w, &editor, &at).await;
    assert_eq!(files(&seen), ["draft"], "{seen:?}");
    let (_, all) = as_(&w, &w.admin_cookie, &at).await;
    assert_eq!(files(&all), ["draft", "secret"], "{all:?}");
    w.db.teardown().await
}

#[tokio::test]
async fn a_layers_changes_are_never_unread_in_the_log_either() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    space_agent(&w.stores, w.admin_id, "ops", "raw").await?;
    let mut changed = serde_json::to_value(spec("raw"))?;
    changed["description"] = json!("draft");
    let (status, _) = w
        .json(
            Method::PUT,
            "/api/agents/ops",
            None,
            Some(&w.admin_cookie),
            Some(changed),
        )
        .await;
    assert!(status.is_success());
    let layer = pending_version(&w.db.conn, "agent", "ops").await?;
    put(
        &w.stores,
        &layer_of("ops", layer, w.admin_id),
        "notes",
        None,
        &md("N", "x"),
        run(),
    )
    .await?;
    let log = format!("/api/agents/ops/memory/changes?layer={layer}");
    let (_, unread) = as_(&w, &w.admin_cookie, &format!("{log}&unread=true")).await;
    assert_eq!(unread["total"], 0, "{unread:?}");
    let (_, read) = as_(&w, &w.admin_cookie, &format!("{log}&unread=false")).await;
    assert_eq!(read["total"], 1, "{read:?}");
    let (_, overview) = as_(
        &w,
        &w.admin_cookie,
        &format!("/api/agents/ops/memory?layer={layer}"),
    )
    .await;
    assert_eq!(overview["unread"], 0, "{overview:?}");
    w.db.teardown().await
}

#[tokio::test]
async fn a_layer_only_reader_never_sees_the_live_text_a_change_replaced() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    space_agent(&w.stores, w.admin_id, "ops", "raw").await?;
    put(
        &w.stores,
        &live("ops"),
        "secret",
        None,
        &md("Hidden brief", "live text"),
        run(),
    )
    .await?;
    let (editor_id, editor) = w.cookie(&["member", "editor"]).await?;
    let mut changed = serde_json::to_value(spec("raw"))?;
    changed["description"] = json!("draft");
    let (status, _) = w
        .json(
            Method::PUT,
            "/api/agents/ops",
            None,
            Some(&editor),
            Some(changed),
        )
        .await;
    assert!(status.is_success());
    let own = pending_version(&w.db.conn, "agent", "ops").await?;
    let view = layer_of("ops", own, editor_id);
    // A draft run's write over the live file it reads through to, then over its own row.
    let r = run();
    put(&w.stores, &view, "secret", Some(1), &md("Draft", "one"), r).await?;
    put(&w.stores, &view, "mine", None, &md("Mine", "a"), r).await?;
    put(&w.stores, &view, "mine", Some(1), &md("Mine", "b"), run()).await?;
    let log = format!("/api/agents/ops/memory/changes?layer={own}");
    let (status, page) = as_(&w, &editor, &format!("{log}&sort=file&order=asc")).await;
    assert_eq!(status, StatusCode::OK, "{page:?}");
    let items = page["items"].as_array().cloned().unwrap_or_default();
    let briefs: Vec<(Value, Value)> = items
        .iter()
        .map(|c| (c["file"].clone(), c["h1_before"].clone()))
        .collect();
    assert_eq!(
        briefs,
        [
            (json!("mine"), Value::Null),
            (json!("mine"), json!("Mine")),
            (json!("secret"), Value::Null),
        ],
        "the layer's own before stays, the live one is blank"
    );
    let (_, found) = as_(&w, &editor, &format!("{log}&q=hidden")).await;
    assert_eq!(found["total"], 0, "a search never matches it: {found:?}");
    let id = items[2]["id"].clone();
    let one = format!("/api/agents/ops/memory/changes/{id}?layer={own}");
    let (status, detail) = as_(&w, &editor, &one).await;
    assert_eq!(status, StatusCode::OK, "{detail:?}");
    assert!(
        detail.get("before").is_none() && detail["after"] == json!(md("Draft", "one")),
        "{detail:?}"
    );
    // A live reader sees what the layer replaced.
    let (_, full) = as_(&w, &w.admin_cookie, &one).await;
    assert_eq!(
        (full["before"].clone(), full["h1_before"].clone()),
        (
            json!(md("Hidden brief", "live text")),
            json!("Hidden brief")
        )
    );
    w.db.teardown().await
}

#[tokio::test]
async fn a_layer_of_someone_elses_personal_agent_answers_like_a_missing_one() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    space_agent(&w.stores, w.admin_id, "ops", "raw").await?;
    let (_, owner) = w.cookie(&["member"]).await?;
    let mut body = serde_json::to_value(spec("raw"))?;
    body["slug"] = json!("own");
    body["scope"] = json!("personal");
    let (status, made) = w
        .json(Method::POST, "/api/agents", None, Some(&owner), Some(body))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{made:?}");
    let mut changed = serde_json::to_value(spec("raw"))?;
    changed["description"] = json!("draft");
    let (status, _) = w
        .json(
            Method::PUT,
            "/api/agents/ops",
            None,
            Some(&w.admin_cookie),
            Some(changed),
        )
        .await;
    assert!(status.is_success());
    let layer = pending_version(&w.db.conn, "agent", "ops").await?;
    let theirs = as_(
        &w,
        &w.admin_cookie,
        &format!("/api/agents/own/memory?layer={layer}"),
    )
    .await;
    let missing = as_(
        &w,
        &w.admin_cookie,
        &format!("/api/agents/nosuch/memory?layer={layer}"),
    )
    .await;
    assert_eq!(theirs.0, StatusCode::NOT_FOUND, "{theirs:?}");
    assert_eq!(theirs, missing);
    w.db.teardown().await
}
