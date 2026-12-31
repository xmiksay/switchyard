//! A draft state layer does not change hands with its draft (issue #84): a pending version is
//! edited in place, so another editor taking it over would read what the previous author's draft
//! runs stored. The layer is emptied when the author changes (and kept when the author edits
//! their own draft again), and a person's `/api/state` edit authorized against the old author is
//! refused under the write's lock.

use crate::api_support;
use crate::state_api::{draft_layer, entry};

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use serde_json::{Value, json};
use uuid::Uuid;

use api_support::{Harness, admin, approve_all, setup, with_cookie};
use switchyard::model::{DraftLayer, Scope, StatePartition, StateTtl, StateWrite};
use switchyard::store::{StateEdit, StoreError};

/// How many rows (entries and tombstones) draft layer `layer` holds.
pub(crate) async fn layer_rows(conn: &DatabaseConnection, layer: Uuid) -> Result<i64> {
    let row = conn
        .query_one(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT count(*) AS n FROM state_entries WHERE layer = $1",
            [layer.into()],
        ))
        .await?
        .context("a count")?;
    Ok(row.try_get("", "n")?)
}

/// `cookie` saves the space script `stash` with `source`; its pending version's id.
pub(crate) async fn edit_stash(h: &Harness, cookie: &str, source: &str) -> Result<Uuid> {
    let body = json!({"output_schema": {}, "access": "read", "source": source});
    let (status, resp) =
        with_cookie(h, cookie, Method::PUT, "/api/scripts/stash", Some(body)).await;
    anyhow::ensure!(status == StatusCode::OK, "editing stash: {resp:?}");
    Ok(resp["pending"]["version_id"]
        .as_str()
        .context("a pending version")?
        .parse()?)
}

/// `cookie`'s draft run of `stash` through the space endpoint `stashes`: its value.
pub(crate) async fn draft_run(h: &Harness, cookie: &str) -> Result<Value> {
    let body = json!({"args": {}, "endpoint": "stashes"});
    let (status, run) = with_cookie(
        h,
        cookie,
        Method::POST,
        "/api/scripts/stash/test",
        Some(body),
    )
    .await;
    anyhow::ensure!(status == StatusCode::OK, "draft run: {run:?}");
    Ok(run["value"].clone())
}

/// How many keys `cookie` sees in `layer`, or the refusal's status.
async fn keys(h: &Harness, cookie: &str, layer: Uuid) -> (StatusCode, Value) {
    let path = format!("/api/state?partition=draft:{layer}");
    let (status, list) = with_cookie(h, cookie, Method::GET, &path, None).await;
    (status, list["total"].clone())
}

/// The approved space script `stash` on the space endpoint `stashes`.
pub(crate) async fn stash_world(h: &Harness) -> Result<()> {
    for (path, body) in [
        (
            "/api/scripts",
            json!({"slug": "stash", "scope": "space", "output_schema": {}, "source": "1",
                   "access": "read"}),
        ),
        (
            "/api/endpoints",
            json!({"slug": "stashes", "scope": "space", "items": [{"script": "stash"}]}),
        ),
    ] {
        let (status, resp) = admin(h, Method::POST, path, Some(body)).await;
        anyhow::ensure!(status == StatusCode::CREATED, "{path}: {resp:?}");
    }
    approve_all(h).await;
    Ok(())
}

#[tokio::test]
async fn a_new_author_starts_from_an_empty_layer() -> Result<()> {
    let h = setup().await?;
    stash_world(&h).await?;
    let (_, a) = h.cookie_for(&["member", "editor"]).await?;
    let (_, b) = h.cookie_for(&["member", "editor"]).await?;

    // A's draft run stores something in the draft's layer.
    let layer = edit_stash(&h, &a, r#"state_set("ns", "k", "from-a", #{}).await?; 1"#).await?;
    assert_eq!(draft_run(&h, &a).await?, json!(1));
    assert_eq!(keys(&h, &a, layer).await, (StatusCode::OK, json!(1)));

    // A editing their own draft again keeps the layer.
    let read = r#"state_get("ns", "k").await?"#;
    assert_eq!(edit_stash(&h, &a, read).await?, layer, "edited in place");
    assert_eq!(keys(&h, &a, layer).await, (StatusCode::OK, json!(1)));
    assert_eq!(draft_run(&h, &a).await?["value"], json!("from-a"));

    // B takes the draft over: same version, an empty layer — read through to the space only.
    let taken = edit_stash(&h, &b, r#"let seen = state_get("ns", "k").await?; seen"#).await?;
    assert_eq!(taken, layer, "edited in place");
    assert_eq!(layer_rows(&h.db.conn, layer).await?, 0);
    assert_eq!(keys(&h, &b, layer).await, (StatusCode::OK, json!(0)));
    assert_eq!(draft_run(&h, &b).await?, Value::Null);
    // And A no longer reads it at all.
    assert_eq!(keys(&h, &a, layer).await.0, StatusCode::NOT_FOUND);
    h.db.teardown().await
}

#[tokio::test]
async fn an_edit_authorized_against_the_old_author_is_refused() -> Result<()> {
    let h = setup().await?;
    let (a_id, a) = h.cookie_for(&["member", "editor"]).await?;
    let (b_id, b) = h.cookie_for(&["member", "editor"]).await?;
    let name = draft_layer(&h, &a, "handed").await?;
    let layer: Uuid = name.trim_start_matches("draft:").parse()?;
    let (status, _) = with_cookie(
        &h,
        &a,
        Method::PUT,
        &entry(&name, "ns", "k"),
        Some(json!({"value": "a"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // A's edit was authorized (A is the author) — then B takes the draft over before it lands.
    let body = json!({"output_schema": {}, "source": "2"});
    let (status, resp) = with_cookie(&h, &b, Method::PUT, "/api/scripts/handed", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{resp:?}");
    let edit = |author: Uuid| StateEdit {
        actor: Some(author),
        part: StatePartition {
            scope: Scope::Space,
            layer: Some(DraftLayer {
                version: layer,
                author: Some(author),
            }),
        },
        namespace: "ns",
        key: "k",
    };
    let state = h.stores.state();
    let set = state
        .set_by(
            edit(a_id),
            StateWrite::Value(json!("late")),
            StateTtl::Keep,
            100,
            None,
        )
        .await;
    assert!(matches!(set, Err(StoreError::DraftLayerGone)), "{set:?}");
    let retime = state.retime_by(edit(a_id), None, 100, None).await;
    assert!(
        matches!(retime, Err(StoreError::DraftLayerGone)),
        "{retime:?}"
    );
    let delete = state.delete_by(edit(a_id), None).await;
    assert!(
        matches!(delete, Err(StoreError::DraftLayerGone)),
        "{delete:?}"
    );
    assert_eq!(
        layer_rows(&h.db.conn, layer).await?,
        0,
        "nothing of A's landed"
    );

    // Through the API A is told the partition is gone; the new author writes as before.
    let (status, _) = with_cookie(
        &h,
        &a,
        Method::PUT,
        &entry(&name, "ns", "k"),
        Some(json!({"value": "again"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let set = state
        .set_by(
            edit(b_id),
            StateWrite::Value(json!("b")),
            StateTtl::Keep,
            100,
            None,
        )
        .await?;
    assert!(
        matches!(set, switchyard::model::StateWriteOutcome::Written(_)),
        "{set:?}"
    );
    h.db.teardown().await
}
