//! `/api/state` over draft layers (issue #81): a decided version's layer is gone for reads and
//! edits alike — through the API and, for an edit already past its partition check, in the
//! store itself — a person's delete of a missing key leaves no tombstone, `PATCH` needs `ttl_ms`,
//! and copying a read-through entry into a layer counts against the key limit.

use crate::api_support;
use crate::state_api::{draft_layer, entry};

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use serde_json::json;
use uuid::Uuid;

use api_support::{Harness, admin, setup, setup_with};
use switchyard::model::{DraftLayer, Scope, StatePartition, StateTtl, StateWrite};
use switchyard::store::{StateEdit, StoreError};

/// Decides the change set holding `version` (`approve` | `reject` | `discard`) as the admin.
pub(crate) async fn decide(h: &Harness, version: &str, decision: &str) -> Result<()> {
    let (status, sets) = admin(h, Method::GET, "/api/changes?limit=500", None).await;
    anyhow::ensure!(status == StatusCode::OK, "{sets:?}");
    let set = sets["items"]
        .as_array()
        .context("change sets")?
        .iter()
        .find(|s| s.to_string().contains(version))
        .with_context(|| format!("no change set holds {version}"))?;
    let (status, body) = admin(
        h,
        Method::POST,
        &format!("/api/changes/{version}/{decision}"),
        Some(json!({"set_hash": set["set_hash"]})),
    )
    .await;
    anyhow::ensure!(status == StatusCode::OK, "{decision}: {body:?}");
    Ok(())
}

async fn count(h: &Harness, sql: &str) -> Result<i64> {
    let row =
        h.db.conn
            .query_one(Statement::from_string(DatabaseBackend::Postgres, sql))
            .await?
            .context("a count")?;
    Ok(row.try_get("", "n")?)
}

#[tokio::test]
async fn a_decided_versions_layer_is_gone_for_reads_and_edits() -> Result<()> {
    let h = setup().await?;
    let mut decided = Vec::new();
    for (slug, decision) in [("approved-one", "approve"), ("rejected-one", "reject")] {
        let layer = draft_layer(&h, &h.admin_cookie, slug).await?;
        let at = entry(&layer, "ns", "k");
        let (status, _) = admin(&h, Method::PUT, &at, Some(json!({"value": 1}))).await;
        assert_eq!(status, StatusCode::OK);
        let version = layer.trim_start_matches("draft:").to_owned();
        decide(&h, &version, decision).await?;
        decided.push(version.parse::<Uuid>()?);
        for (method, body) in [
            (Method::GET, None),
            (Method::PUT, Some(json!({"value": 2}))),
            (Method::PATCH, Some(json!({"ttl_ms": 1000}))),
            (Method::DELETE, None),
        ] {
            let (status, resp) = admin(&h, method.clone(), &at, body).await;
            assert_eq!(
                status,
                StatusCode::NOT_FOUND,
                "{decision} {method}: {resp:?}"
            );
        }
        let (status, _) = admin(
            &h,
            Method::GET,
            &format!("/api/state?partition={layer}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    // The store refuses an edit whose layer was decided after the partition was resolved.
    let gone = StatePartition {
        scope: Scope::Space,
        layer: decided.first().map(|&version| DraftLayer {
            version,
            author: Some(h.admin_id),
        }),
    };
    let at = StateEdit {
        actor: Some(h.admin_id),
        part: gone,
        namespace: "ns",
        key: "k",
    };
    let state = h.stores.state();
    let set = state
        .set_by(
            at,
            StateWrite::Value(json!(1)),
            StateTtl::Set(None),
            100,
            None,
        )
        .await;
    assert!(matches!(set, Err(StoreError::DraftLayerGone)), "{set:?}");
    let retime = state.retime_by(at, None, 100, None).await;
    assert!(
        matches!(retime, Err(StoreError::DraftLayerGone)),
        "{retime:?}"
    );
    let delete = state.delete_by(at, None).await;
    assert!(
        matches!(delete, Err(StoreError::DraftLayerGone)),
        "{delete:?}"
    );
    // Nothing of either layer survives its decision.
    let left = count(
        &h,
        "SELECT count(*) AS n FROM state_entries WHERE layer IS NOT NULL",
    )
    .await?;
    assert_eq!(left, 0);
    h.db.teardown().await
}

#[tokio::test]
async fn deleting_a_missing_key_from_a_layer_writes_nothing() -> Result<()> {
    let h = setup().await?;
    let layer = draft_layer(&h, &h.admin_cookie, "quiet").await?;
    let (status, _) = admin(&h, Method::DELETE, &entry(&layer, "ns", "none"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let rows = count(&h, "SELECT count(*) AS n FROM state_entries").await?;
    let audit = count(&h, "SELECT count(*) AS n FROM state_changes").await?;
    assert_eq!((rows, audit), (0, 0));
    h.db.teardown().await
}

#[tokio::test]
async fn a_retime_names_its_ttl() -> Result<()> {
    let h = setup().await?;
    let at = entry("space", "ns", "k");
    admin(
        &h,
        Method::PUT,
        &at,
        Some(json!({"value": 1, "ttl_ms": 60_000})),
    )
    .await;
    let (status, body) = admin(&h, Method::PATCH, &at, Some(json!({}))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body.to_string().contains("ttl_ms is required"), "{body:?}");
    let (_, still) = admin(&h, Method::GET, &at, None).await;
    assert!(
        still["expires_at"].is_string(),
        "the expiry stays: {still:?}"
    );
    assert_eq!(still["writable"], true);
    h.db.teardown().await
}

#[tokio::test]
async fn copying_an_entry_into_a_layer_counts_against_the_key_limit() -> Result<()> {
    let h = setup_with(&[("SY_STATE_MAX_KEYS", "1")]).await?;
    for key in ["a", "b"] {
        // The space holds one key per partition too: use the personal one for the second.
        let part = if key == "a" { "space" } else { "personal" };
        admin(
            &h,
            Method::PUT,
            &entry(part, "ns", key),
            Some(json!({"value": 1})),
        )
        .await;
    }
    let layer = draft_layer(&h, &h.admin_cookie, "tight").await?;
    let (status, _) = admin(
        &h,
        Method::PUT,
        &entry(&layer, "ns", "own"),
        Some(json!({"value": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the layer's one key");
    // `ns/a` is the space's, read through: re-timing it makes a second key of the layer.
    let (status, body) = admin(
        &h,
        Method::PATCH,
        &entry(&layer, "ns", "a"),
        Some(json!({"ttl_ms": 60_000})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body:?}");
    assert!(body.to_string().contains("SY_STATE_MAX_KEYS"), "{body:?}");
    let (status, _) = admin(
        &h,
        Method::PUT,
        &entry(&layer, "ns", "a"),
        Some(json!({"value": 2})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    // Its own key rewrites freely.
    let (status, _) = admin(
        &h,
        Method::PATCH,
        &entry(&layer, "ns", "own"),
        Some(json!({"ttl_ms": 60_000})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    h.db.teardown().await
}
