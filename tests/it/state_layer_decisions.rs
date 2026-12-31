//! Every decision about a draft — approve, reject, discard, withdraw — deletes its state layer's
//! rows in the decision's own transaction (issue #85): nothing of a decided draft's layer stays
//! behind in `state_entries`, and a refused approval leaves it whole.

use crate::api_support;
use crate::state_api::{draft_layer, entry};
use crate::state_api_layers::decide;
use crate::state_layer_author::layer_rows;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::json;
use uuid::Uuid;

use api_support::{Harness, admin, setup};

/// The admin's draft-only space script `slug` with one entry in its draft layer: the layer's
/// version id (its partition is `draft:<id>`).
async fn filled_layer(h: &Harness, slug: &str) -> Result<Uuid> {
    let name = draft_layer(h, &h.admin_cookie, slug).await?;
    for key in ["a", "b"] {
        let at = entry(&name, "ns", key);
        let (status, body) = admin(h, Method::PUT, &at, Some(json!({"value": key}))).await;
        anyhow::ensure!(status == StatusCode::OK, "writing {key}: {body:?}");
    }
    let layer: Uuid = name.trim_start_matches("draft:").parse()?;
    anyhow::ensure!(
        layer_rows(&h.db.conn, layer).await? == 2,
        "the layer holds both keys"
    );
    Ok(layer)
}

/// Decides `slug`'s change set with `decision` and checks its layer is empty afterwards.
async fn decided_layer_is_empty(decision: &str) -> Result<()> {
    let h = setup().await?;
    let slug = format!("decided-{decision}");
    let layer = filled_layer(&h, &slug).await?;
    // Another draft — its own change set — keeps its layer.
    let other = filled_layer(&h, "bystander").await?;
    decide(&h, &layer.to_string(), decision).await?;
    assert_eq!(
        layer_rows(&h.db.conn, layer).await?,
        0,
        "{decision} left rows"
    );
    assert_eq!(
        layer_rows(&h.db.conn, other).await?,
        2,
        "{decision} reached another layer"
    );
    h.db.teardown().await
}

#[tokio::test]
async fn approving_a_draft_deletes_its_layer() -> Result<()> {
    decided_layer_is_empty("approve").await
}

#[tokio::test]
async fn rejecting_a_draft_deletes_its_layer() -> Result<()> {
    decided_layer_is_empty("reject").await
}

#[tokio::test]
async fn discarding_a_draft_deletes_its_layer() -> Result<()> {
    decided_layer_is_empty("discard").await
}

#[tokio::test]
async fn withdrawing_a_draft_deletes_its_layer() -> Result<()> {
    let h = setup().await?;
    let layer = filled_layer(&h, "withdrawn").await?;
    let other = filled_layer(&h, "bystander").await?;
    // Deleting a never-approved object withdraws its pending version.
    let (status, body) = admin(&h, Method::DELETE, "/api/scripts/withdrawn", None).await;
    assert!(status.is_success(), "{status} {body:?}");
    assert_eq!(layer_rows(&h.db.conn, layer).await?, 0);
    assert_eq!(layer_rows(&h.db.conn, other).await?, 2);
    h.db.teardown().await
}

/// An approval refused as invalid (`422`) decides nothing, so the layer keeps its rows: the drop
/// belongs to the decision's transaction. Here the refusal comes from the set's validation,
/// before `close` would drop the layer — the rollback after a later failure is the same
/// transaction's.
#[tokio::test]
async fn a_refused_approval_keeps_the_layer() -> Result<()> {
    let h = setup().await?;
    let layer = filled_layer(&h, "refused").await?;
    // Saving and approving an endpoint that lists the draft twice pulls the draft into a set
    // that fails validation.
    let (status, body) = admin(
        &h,
        Method::POST,
        "/api/endpoints?apply=true",
        Some(json!({"slug": "ep", "scope": "space",
            "items": [{"script": "refused"}, {"script": "refused"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body:?}");
    assert_eq!(layer_rows(&h.db.conn, layer).await?, 2);
    h.db.teardown().await
}
