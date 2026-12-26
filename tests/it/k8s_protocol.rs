//! A k8s job's session, spoken by hand (roadmap Fáze 9): the job token is spent by the first
//! `hello` (a second connect is `401`; a second upgraded socket's `hello` `already_connected`),
//! the session gets its lease right after `welcome`, it may not renew a token (`bad_frame`) nor
//! speak of another lease (`unknown_lease`, closed after three), and its end interrupts the run at
//! once. A token past the start timeout is `401`.

use crate::command_support;
use crate::k8s_support;

use std::time::Duration;

use anyhow::{Context, Result, bail};
use futures::{SinkExt, StreamExt};
use serde_json::json;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use uuid::Uuid;

use switchyard::runner::protocol::{ErrorCode, PROTOCOL, RunnerFrame, ServerFrame};

use command_support::raw::{Raw, refused_status};
use k8s_support::{K8sWorld, Knobs, boxed, eventually};

/// A world whose pods never start on their own; the test is the pod.
async fn world() -> Result<K8sWorld> {
    let knobs = Knobs {
        never_starts: Some(String::new()),
        ..Knobs::default()
    };
    k8s_support::world(2, knobs, vec![boxed("held", &["sleep 5"])]).await
}

/// Starts a run and waits for its Job's token.
async fn token_of_next(k: &K8sWorld) -> Result<(String, String)> {
    let before = k.fake.tokens.lock().unwrap().len();
    let run_id = k8s_support::start(k, "held", json!({})).await;
    if !eventually(Duration::from_secs(5), || {
        k.fake.tokens.lock().unwrap().len() > before
    })
    .await
    {
        bail!("no Job was created");
    }
    let token = k.fake.tokens.lock().unwrap()[before].clone();
    Ok((run_id, token))
}

fn hello() -> Message {
    let frame = RunnerFrame::Hello {
        protocol: PROTOCOL,
        runner_version: "test".into(),
        hostname: "pod".into(),
        capacity: 1,
        leases: Default::default(),
    };
    Message::Text(serde_json::to_string(&frame).unwrap_or_default().into())
}

#[tokio::test]
async fn a_job_token_is_spent_by_its_hello_and_held_to_its_lease() -> Result<()> {
    let k = world().await?;
    let (run_id, token) = token_of_next(&k).await?;
    let (mut raw, welcome) = Raw::hello(k.addr, &token, PROTOCOL).await?;
    let lease = match welcome {
        ServerFrame::Welcome {
            runner_id,
            name,
            token_expires_at,
            token_ttl_ms,
            ..
        } => {
            assert_eq!(runner_id, k.pool);
            assert_eq!((token_expires_at, token_ttl_ms), (None, 0));
            name
        }
        other => bail!("expected welcome, got {other:?}"),
    };
    let leased = match raw.recv().await? {
        ServerFrame::Lease { lease, image, .. } => {
            assert_eq!(image.as_deref(), Some("busybox:1.36"));
            lease
        }
        other => bail!("expected the lease, got {other:?}"),
    };
    assert_eq!(lease, format!("sy-{}", leased.simple()));
    assert_eq!(refused_status(k.addr, &token).await, Some(401), "spent");

    raw.send(&RunnerFrame::TokenRefresh {}).await?;
    assert!(matches!(
        raw.recv().await?,
        ServerFrame::Error {
            code: ErrorCode::BadFrame,
            ..
        }
    ));
    raw.send(&RunnerFrame::Heartbeat {
        leases: [leased].into(),
    })
    .await?;
    let foreign = Uuid::new_v4();
    for _ in 0..3 {
        raw.send(&RunnerFrame::Started { lease: foreign }).await?;
    }
    for _ in 0..3 {
        let refused = raw
            .until(|f| matches!(f, ServerFrame::Error { .. }))
            .await?;
        assert!(
            matches!(
                refused,
                ServerFrame::Error {
                    code: ErrorCode::UnknownLease,
                    ..
                }
            ),
            "{refused:?}"
        );
    }
    // The close's own `error` frame, then the close.
    let mut closed = false;
    for _ in 0..3 {
        if raw.recv().await.is_err() {
            closed = true;
            break;
        }
    }
    assert!(closed, "closed after three refusals");
    let done = k8s_support::ended(&k, &run_id).await;
    assert_eq!(done["status"], json!("interrupted"), "{done:?}");
    k.w.db.teardown().await
}

#[tokio::test]
async fn a_second_hello_with_one_token_is_already_connected() -> Result<()> {
    let k = world().await?;
    let (_, token) = token_of_next(&k).await?;
    let open = || async {
        let mut req = format!("ws://{}/runner/connect", k.addr).into_client_request()?;
        req.headers_mut().insert(
            http::header::AUTHORIZATION,
            format!("Bearer {token}").parse()?,
        );
        anyhow::Ok(tokio_tungstenite::connect_async(req).await?.0)
    };
    // Both upgrade: the token is checked, not spent, before the upgrade.
    let (mut a, mut b) = (open().await?, open().await?);
    a.send(hello()).await?;
    b.send(hello()).await?;
    let first = a.next().await.context("a reply")??;
    assert!(first.to_text()?.contains("\"welcome\""), "{first:?}");
    let second = b.next().await.context("b reply")??;
    assert!(
        second.to_text()?.contains("already_connected"),
        "{second:?}"
    );
    k.w.db.teardown().await
}

#[tokio::test]
async fn a_token_past_the_start_timeout_is_refused() -> Result<()> {
    let k = world().await?;
    let (run_id, token) = token_of_next(&k).await?;
    let done = k8s_support::ended(&k, &run_id).await;
    assert!(done.to_string().contains("k8s_start_timeout"), "{done:?}");
    assert_eq!(refused_status(k.addr, &token).await, Some(401));
    assert_eq!(
        refused_status(k.addr, "sy_job_never-minted").await,
        Some(401)
    );
    k.w.db.teardown().await
}
