//! `/api/state` and MCP `state.*` are strict (issue #81): an unknown query parameter, body field
//! or tool argument is refused before anything is resolved — a misspelled `partition` never
//! falls back to the live space — and a delete's guard answers a missing key `404` whatever it
//! says, while `expected_version = 0` (only if absent) is meaningless for a delete (`422`).

use crate::api_support;
use crate::cp_world::{call, token};
use crate::nested_support;
use crate::state_api::{draft_layer, entry};

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use serde_json::json;

use api_support::{admin, setup};

async fn count(db: &DatabaseConnection, sql: &str) -> Result<i64> {
    let row = db
        .query_one(Statement::from_string(DatabaseBackend::Postgres, sql))
        .await?
        .context("a count")?;
    Ok(row.try_get("", "n")?)
}

const ENTRIES: &str = "SELECT count(*) AS n FROM state_entries";
const AUDIT: &str = "SELECT count(*) AS n FROM state_changes";

#[tokio::test]
async fn a_misspelled_parameter_is_refused_and_writes_nothing() -> Result<()> {
    let h = setup().await?;
    let layer = draft_layer(&h, &h.admin_cookie, "strict-draft").await?;
    let typo = format!("/api/state/entry?partiton={layer}&namespace=ns&key=k");

    let (status, body) = admin(&h, Method::PUT, &typo, Some(json!({"value": 1}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body:?}");
    assert!(body["error"].to_string().contains("partiton"), "{body:?}");
    assert_eq!(count(&h.db.conn, ENTRIES).await?, 0, "nothing written");
    assert_eq!(count(&h.db.conn, AUDIT).await?, 0, "nothing audited");

    // A space entry the typo'd delete would otherwise remove.
    let (status, _) = admin(
        &h,
        Method::PUT,
        &entry("space", "ns", "k"),
        Some(json!({"value": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = admin(&h, Method::DELETE, &typo, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body:?}");
    let (status, _) = admin(&h, Method::GET, &entry("space", "ns", "k"), None).await;
    assert_eq!(status, StatusCode::OK, "the space entry is still there");
    assert_eq!(
        count(&h.db.conn, AUDIT).await?,
        1,
        "only the set is audited"
    );

    for (method, body) in [
        (Method::GET, None),
        (Method::PATCH, Some(json!({"ttl_ms": null}))),
    ] {
        let (status, got) = admin(&h, method.clone(), &typo, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{method}: {got:?}");
    }
    let (status, got) = admin(&h, Method::GET, "/api/state/partitions?partiton=x", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{got:?}");
    let (status, got) = admin(&h, Method::GET, "/api/state?partiton=space", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{got:?}");
    let (status, got) = admin(
        &h,
        Method::PUT,
        &entry("space", "ns", "k"),
        Some(json!({"value": 2, "ttl": 5})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "a body was strict already (axum's JSON rejection, as on every route): {got:?}"
    );
    h.db.teardown().await
}

#[tokio::test]
async fn a_guarded_delete_of_a_missing_key_is_not_found_and_zero_is_refused() -> Result<()> {
    let h = setup().await?;
    let missing = format!("{}&expected_version=3", entry("space", "ns", "gone"));
    let (status, body) = admin(&h, Method::DELETE, &missing, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body:?}");

    let at = entry("space", "ns", "k");
    let (status, _) = admin(&h, Method::PUT, &at, Some(json!({"value": 1}))).await;
    assert_eq!(status, StatusCode::OK);
    let zero_on_missing = format!("{}&expected_version=0", entry("space", "ns", "gone"));
    for target in [format!("{at}&expected_version=0"), zero_on_missing] {
        let (status, body) = admin(&h, Method::DELETE, &target, None).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{target}: {body:?}"
        );
    }
    let (status, _) = admin(&h, Method::GET, &at, None).await;
    assert_eq!(status, StatusCode::OK, "a refused delete keeps the entry");
    h.db.teardown().await
}

#[tokio::test]
async fn the_control_plane_refuses_unknown_arguments_and_a_zero_delete_guard() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    let (_, admin) = token(&w, &["member", "admin"]).await?;
    let typo = json!({"partiton": "personal", "namespace": "ns", "key": "k", "value": 1});
    let (err, refused) = call(&w, &admin, "state.set", typo).await;
    assert!(err && refused.to_string().contains("partiton"), "{refused}");
    assert_eq!(count(&w.db.conn, ENTRIES).await?, 0, "nothing written");
    assert_eq!(count(&w.db.conn, AUDIT).await?, 0, "nothing audited");
    let (err, refused) = call(&w, &admin, "state.list", json!({"partiton": "personal"})).await;
    assert!(err && refused.to_string().contains("partiton"), "{refused}");
    for tool in ["state.get", "state.delete"] {
        let args = json!({"namespace": "ns", "key": "k", "colour": "red"});
        let (err, refused) = call(&w, &admin, tool, args).await;
        assert!(
            err && refused.to_string().contains("colour"),
            "{tool}: {refused}"
        );
    }
    let ttl = json!({"namespace": "ns", "key": "k", "ttl_ms": null, "colour": "red"});
    let (err, refused) = call(&w, &admin, "state.ttl", ttl).await;
    assert!(err && refused.to_string().contains("colour"), "{refused}");

    let missing = json!({"namespace": "ns", "key": "gone", "expected_version": 3});
    let (err, refused) = call(&w, &admin, "state.delete", missing).await;
    assert!(
        err && refused.to_string().contains("not found"),
        "{refused}"
    );
    let (err, set) = call(
        &w,
        &admin,
        "state.set",
        json!({"namespace": "ns", "key": "k", "value": 1}),
    )
    .await;
    assert!(!err, "{set}");
    let zero = json!({"namespace": "ns", "key": "k", "expected_version": 0});
    let (err, refused) = call(&w, &admin, "state.delete", zero).await;
    assert!(
        err && refused.to_string().contains("expected_version"),
        "{refused}"
    );
    let (err, got) = call(
        &w,
        &admin,
        "state.get",
        json!({"namespace": "ns", "key": "k"}),
    )
    .await;
    assert!(!err, "a refused delete keeps the entry: {got}");
    w.db.teardown().await
}
