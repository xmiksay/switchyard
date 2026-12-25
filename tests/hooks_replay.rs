//! Fáze 3: replaying a delivery against the draft (S7, Rozhodnutí 3/O3) and `event()` across
//! child runs.

mod common;
mod fixture;
mod nested_support;
mod trigger_support;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::json;

use switchyard::model::{EndpointItem, Scope};
use switchyard::server::triggers::dispatcher::drain;

use common::versions;
use nested_support::endpoint;
use trigger_support::{script, world};

#[tokio::test]
async fn a_pasted_payload_replays_against_the_authors_draft() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    w.space_hook("gh", "echo", json!({})).await;
    let draft = script(
        Scope::Space,
        "echo",
        "#{ draft: true, event: event() }",
        &[],
        &[],
    );
    versions::propose(&w.stores, w.admin_id, vec![versions::script(&draft)]).await?;
    let replay = json!({"payload": {"headers": {"X-GitHub-Event": "ping", "Cookie": "c"},
                                    "body": {"zen": "yes"}}});
    let (status, result) = w
        .json(
            Method::POST,
            "/api/hooks/gh/replay",
            None,
            Some(&w.admin_cookie),
            Some(replay.clone()),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{result:?}");
    let value = &result["value"];
    assert_eq!(value["draft"], true, "{result:?}");
    assert_eq!(value["event"]["type"], "ping");
    assert_eq!(value["event"]["body"], json!({"zen": "yes"}));
    assert!(value["event"]["headers"].get("cookie").is_none());
    assert!(
        value["event"]["delivery_id"]
            .as_str()
            .is_some_and(|d| d.starts_with("replay:"))
    );
    let run_id: uuid::Uuid = serde_json::from_value(result["run_id"].clone())?;
    let run = w.run(run_id).await;
    assert!(run.draft);
    assert_eq!(run.summary.channel, switchyard::store::RunChannel::Test);

    // Only the draft's author runs it.
    let (_, other) = w.cookie(&["member", "approver", "admin"]).await?;
    let (status, _) = w
        .json(
            Method::POST,
            "/api/hooks/gh/replay",
            None,
            Some(&other),
            Some(replay),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    Ok(())
}

#[tokio::test]
async fn a_stored_delivery_replays_only_for_who_may_read_it() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    w.space_hook("gh", "echo", json!({})).await;
    w.deliver_signed("gh", "d-1", json!({"secret": "payload"}))
        .await;
    let id = w.deliveries("gh").await[0].id;
    let stored = json!({"delivery": id});

    // An approver may test-run the approved script, but not read the hook's deliveries.
    let (_, approver) = w.cookie(&["member", "approver"]).await?;
    let (status, _) = w
        .json(
            Method::POST,
            "/api/hooks/gh/replay",
            None,
            Some(&approver),
            Some(stored.clone()),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = w
        .json(
            Method::POST,
            "/api/hooks/gh/replay",
            None,
            Some(&approver),
            Some(json!({"payload": {"body": {}}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let (_, reviewer) = w.cookie(&["member", "approver", "hook.gh.review"]).await?;
    let (status, result) = w
        .json(
            Method::POST,
            "/api/hooks/gh/replay",
            None,
            Some(&reviewer),
            Some(stored),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{result:?}");
    assert_eq!(result["value"]["body"], json!({"secret": "payload"}));
    assert_eq!(result["value"]["delivery_id"], "replay:d-1");
    // The delivery itself is untouched.
    assert_eq!(w.deliveries("gh").await[0].status, "pending");
    Ok(())
}

#[tokio::test]
async fn an_endpoint_call_starts_without_the_event() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    let x = endpoint(
        Scope::Space,
        "x",
        vec![EndpointItem::Script(nested_support::slug("echo"))],
    );
    let asker = script(
        Scope::Space,
        "ask-x",
        r#"#{ mine: event().delivery_id, child: endpoint("x", "echo", #{}).await? }"#,
        &[],
        &["x"],
    );
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::endpoint(&x), versions::script(&asker)],
    )
    .await?;
    w.space_hook("ask", "ask-x", json!({})).await;
    w.deliver_signed("ask", "d-9", json!({})).await;
    drain(&w.state).await;
    let d = &w.deliveries("ask").await[0];
    assert_eq!(d.status, "succeeded", "{:?}", d.error);
    let value = w
        .run(d.run_id.expect("run"))
        .await
        .output_redacted
        .expect("value");
    assert_eq!(value, json!({"mine": "d-9", "child": null}));
    Ok(())
}
