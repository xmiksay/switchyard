//! Fáze 5 "Hotovo", end to end: install → approve → the admin sets the hook's secret, picks a
//! handler and enables it (the ordinary hooks API) → a signed delivery runs the handler, which
//! calls the plugin's normalizer through `endpoint()` (a child run) and the plugin's instance with
//! the configured token — against the fixture upstream instead of the real service.

mod common;
mod fixture;
mod nested_support;
mod plugin_support;
mod trigger_support;

use std::collections::BTreeSet;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use sea_orm::{ConnectionTrait, Statement};
use serde_json::json;

use switchyard::model::Scope;
use switchyard::server::triggers::dispatcher::drain;

use common::versions;
use nested_support::world;
use plugin_support::{TOKEN, V1, apply};
use trigger_support::{SECRET, TWorld, script};

const HANDLER: &str = r#"
let e = endpoint("example", "example-normalize", #{ "event": json_stringify(event())? }).await?;
let item = api("example", "example-get-item", #{ "id": "1" }).await?;
#{ "normalized": e, "title": item["title"] }
"#;

#[tokio::test]
async fn a_signed_delivery_runs_the_handler_and_the_plugins_normalizer() -> Result<()> {
    let Some(w) = world(&[]).await? else {
        return Ok(());
    };
    apply(&w, V1, Some(TOKEN), false).await?;
    let handler = script(Scope::Space, "handler", HANDLER, &["example"], &["example"]);
    versions::propose(&w.stores, w.admin_id, vec![versions::script(&handler)]).await?;
    versions::approve_all(&w.stores, w.admin_id).await?;

    let w = TWorld(w);
    let (status, hook) = w
        .json(
            Method::GET,
            "/api/hooks/example-events",
            None,
            Some(&w.admin_cookie),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{hook:?}");
    assert_eq!(hook["enabled"], false);
    let (status, view) = w
        .json(
            Method::PUT,
            "/api/hooks/example-events",
            None,
            Some(&w.admin_cookie),
            Some(json!({
                "verify": hook["verify"], "script": "handler", "secret": SECRET, "enabled": true,
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{view:?}");

    let (status, body) = w
        .deliver_signed("example-events", "d-1", json!({"id": 7}))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body:?}");
    assert_eq!(drain(&w.state).await, 1);
    let delivery = &w.deliveries("example-events").await[0];
    assert_eq!(delivery.status.as_str(), "succeeded", "{delivery:?}");
    let run_id = delivery.run_id.context("a run")?;
    let run = w.run(run_id).await;
    assert_eq!(
        run.output_redacted,
        Some(json!({"normalized": {"type": "push", "id": 7}, "title": "One"}))
    );
    let children =
        w.db.conn
            .query_all(Statement::from_sql_and_values(
                w.db.conn.get_database_backend(),
                "SELECT target_slug FROM runs WHERE parent_run_id = $1",
                [run_id.into()],
            ))
            .await?;
    let targets: BTreeSet<String> = children
        .iter()
        .map(|r| r.try_get::<String>("", "target_slug"))
        .collect::<Result<_, _>>()?;
    assert!(targets.contains("example-normalize"), "{targets:?}");
    // The instance went out with the plugin's token.
    let seen = w.fixture.seen();
    let call = seen
        .iter()
        .find(|s| s.raw_path_and_query == "/items/1")
        .context("the api call")?;
    assert_eq!(
        call.headers.get("x-api-key").map(String::as_str),
        Some(TOKEN)
    );
    Ok(())
}
