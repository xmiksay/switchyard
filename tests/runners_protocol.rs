//! The runner protocol from a hand-driven client (roadmap Fáze 6, "Hotovo"): a frame about
//! another runner's lease is refused `unknown_lease` and never reaches the run, a second
//! connection is refused, an unknown or revoked token gets `401` without an upgrade, protocol 2
//! is unsupported, a lease no heartbeat renews ends `interrupted` (`runner_lost`), a lease the
//! server does not know (a restart, O2) is cancelled on `hello`, and a renewed token replaces the
//! old one only once acked (O3). Skipped without `TEST_DATABASE_URL`.

mod command_support;
mod common;
mod fixture;
mod nested_support;
mod trigger_support;

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::time::Duration;

use anyhow::{Result, bail};
use axum::http::{Method, StatusCode};
use serde_json::json;
use uuid::Uuid;

use switchyard::exec::Stream;
use switchyard::model::{Access, EndpointItem, Scope};
use switchyard::runner::protocol::{ErrorCode, JobResult, RunnerFrame, ServerFrame, StreamResult};

use command_support::raw::{Raw, refused_status};
use command_support::runner::{LEASE_TTL, register};
use command_support::{command, wait_run, world_runner};
use common::versions;
use nested_support::{World, endpoint, slug};

/// The world with command `held` (labels `raw`) on endpoint `raws`; returns a caller token.
async fn raw_world() -> Result<Option<(World, SocketAddr, String)>> {
    let Some((w, addr)) = world_runner(None, &[]).await? else {
        return Ok(None);
    };
    let mut held = command("held", &["true"], Vec::new());
    held.runner.labels = ["raw".to_owned()].into();
    let mut ep = endpoint(
        Scope::Space,
        "raws",
        vec![EndpointItem::Command(slug("held"))],
    );
    ep.write_ceiling = Access::Write;
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::command(&held), versions::endpoint(&ep)],
    )
    .await?;
    let (_, token) = w.user_token(&["member", "endpoint.raws.call"]).await?;
    Ok(Some((w, addr, token)))
}

async fn start_held(w: &World, token: &str) -> String {
    let (status, body) = w
        .json(
            Method::POST,
            "/api/v1/raws/held?wait=0",
            Some(token),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body:?}");
    body["run_id"].as_str().unwrap_or_default().to_owned()
}

async fn take_lease(raw: &mut Raw) -> Result<Uuid> {
    match raw
        .until(|f| matches!(f, ServerFrame::Lease { .. }))
        .await?
    {
        ServerFrame::Lease { lease, .. } => Ok(lease),
        other => bail!("{other:?}"),
    }
}

fn exited(stdout: &str) -> JobResult {
    let s = |t: &str| StreamResult {
        text: t.into(),
        bytes: t.len() as u64,
        truncated: false,
    };
    JobResult::Exited {
        exit_code: Some(0),
        signal: None,
        timed_out: false,
        duration_ms: 1,
        queued_ms: 0,
        stdout: s(stdout),
        stderr: s(""),
    }
}

#[tokio::test]
async fn a_frame_about_another_runners_lease_is_refused() -> Result<()> {
    let Some((w, addr, token)) = raw_world().await? else {
        return Ok(());
    };
    let (_, a_token) = register(&w, "a", Scope::Space, &["raw"]).await?;
    let (_, b_token) = register(&w, "b", Scope::Space, &["other"]).await?;
    let (mut a, welcome) = Raw::hello(addr, &a_token, 1).await?;
    assert!(
        matches!(welcome, ServerFrame::Welcome { .. }),
        "{welcome:?}"
    );
    let run_id = start_held(&w, &token).await;
    let lease = take_lease(&mut a).await?;

    // A second connection of A is refused; B cannot touch A's lease.
    let (_, second) = Raw::hello(addr, &a_token, 1).await?;
    assert!(
        matches!(
            second,
            ServerFrame::Error {
                code: ErrorCode::AlreadyConnected,
                ..
            }
        ),
        "{second:?}"
    );
    let (mut b, _) = Raw::hello(addr, &b_token, 1).await?;
    b.send(&RunnerFrame::Heartbeat {
        leases: BTreeSet::from([lease]),
    })
    .await?;
    assert_eq!(
        b.recv().await?,
        ServerFrame::Cancel { lease },
        "not B's lease"
    );
    for frame in [
        RunnerFrame::Started { lease },
        RunnerFrame::Event {
            lease,
            seq: 1,
            stream: Stream::Stdout,
            line: "from b".into(),
        },
        RunnerFrame::Finish {
            lease,
            result: exited("from b"),
        },
    ] {
        b.send(&frame).await?;
        let reply = b.recv().await?;
        assert!(
            matches!(reply, ServerFrame::Error { code: ErrorCode::UnknownLease, lease: Some(l), .. } if l == lease),
            "{reply:?}"
        );
    }
    // Three refusals close the connection (after a last `error`).
    let mut closed = false;
    for _ in 0..3 {
        if b.recv().await.is_err() {
            closed = true;
            break;
        }
    }
    assert!(closed, "three refusals close the connection");

    a.send(&RunnerFrame::Started { lease }).await?;
    a.send(&RunnerFrame::Event {
        lease,
        seq: 1,
        stream: Stream::Stdout,
        line: "from a".into(),
    })
    .await?;
    a.send(&RunnerFrame::Finish {
        lease,
        result: exited("from a"),
    })
    .await?;
    let done = wait_run(&w, &token, &run_id, Duration::from_secs(5)).await;
    assert_eq!(done["status"], json!("succeeded"), "{done:?}");
    assert_eq!(done["value"]["stdout"], json!("from a"), "{done:?}");
    let (_, lines) = w
        .json(
            Method::GET,
            &format!("/api/runs/{run_id}/output"),
            None,
            Some(&w.admin_cookie),
            None,
        )
        .await;
    assert!(!lines.to_string().contains("from b"), "{lines:?}");
    // A late frame for the finished lease is unknown too.
    a.send(&RunnerFrame::Started { lease }).await?;
    assert!(matches!(
        a.recv().await?,
        ServerFrame::Error {
            code: ErrorCode::UnknownLease,
            ..
        }
    ));
    w.db.teardown().await
}

#[tokio::test]
async fn bad_tokens_and_protocols_never_get_in() -> Result<()> {
    let Some((w, addr, _)) = raw_world().await? else {
        return Ok(());
    };
    assert_eq!(refused_status(addr, "sy_runner_nope").await, Some(401));
    assert_eq!(refused_status(addr, "").await, Some(401));
    let (id, token) = register(&w, "gone", Scope::Space, &[]).await?;
    w.stores.runner().revoke(id).await?;
    assert_eq!(refused_status(addr, &token).await, Some(401));
    let (_, token) = register(&w, "future", Scope::Space, &[]).await?;
    let (_, reply) = Raw::hello(addr, &token, 2).await?;
    assert!(
        matches!(
            reply,
            ServerFrame::Error {
                code: ErrorCode::ProtocolUnsupported,
                ..
            }
        ),
        "{reply:?}"
    );
    w.db.teardown().await
}

#[tokio::test]
async fn a_lease_without_heartbeat_is_interrupted() -> Result<()> {
    let Some((w, addr, token)) = raw_world().await? else {
        return Ok(());
    };
    let (_, a_token) = register(&w, "a", Scope::Space, &["raw"]).await?;
    let (mut a, _) = Raw::hello(addr, &a_token, 1).await?;
    let run_id = start_held(&w, &token).await;
    let lease = take_lease(&mut a).await?;
    a.send(&RunnerFrame::Started { lease }).await?;
    let (_, running) = w
        .json(
            Method::GET,
            &format!("/api/v1/runs/{run_id}"),
            Some(&token),
            None,
            None,
        )
        .await;
    assert!(
        matches!(running["status"].as_str(), Some("dispatched" | "running")),
        "{running:?}"
    );
    // No heartbeat past the lease TTL.
    tokio::time::sleep(LEASE_TTL + Duration::from_millis(300)).await;
    switchyard::server::runners::supervisor::sweep(&w.state, chrono::Utc::now()).await;
    let done = wait_run(&w, &token, &run_id, Duration::from_secs(5)).await;
    assert_eq!(done["status"], json!("interrupted"), "{done:?}");
    let (detail, _) = w
        .stores
        .run()
        .get(&switchyard::store::RunVisibility::All, run_id.parse()?)
        .await?
        .ok_or_else(|| anyhow::anyhow!("run"))?;
    assert_eq!(
        detail.exec.unwrap_or_default()["error_kind"],
        json!("runner_lost")
    );
    w.db.teardown().await
}

#[tokio::test]
async fn an_unknown_lease_on_hello_is_cancelled() -> Result<()> {
    let Some((w, addr, _)) = raw_world().await? else {
        return Ok(());
    };
    // What a runner reports after the server restarted (O2): leases this server never gave.
    let (_, a_token) = register(&w, "a", Scope::Space, &[]).await?;
    let ghost = Uuid::new_v4();
    let mut req_raw = Raw::hello(addr, &a_token, 1).await?.0;
    req_raw
        .send(&RunnerFrame::Heartbeat {
            leases: BTreeSet::from([ghost]),
        })
        .await?;
    assert_eq!(req_raw.recv().await?, ServerFrame::Cancel { lease: ghost });
    w.db.teardown().await
}

#[tokio::test]
async fn a_renewed_token_replaces_the_old_one_once_acked() -> Result<()> {
    let Some((w, addr, _)) = raw_world().await? else {
        return Ok(());
    };
    let (id, old) = register(&w, "a", Scope::Space, &[]).await?;
    let (mut a, _) = Raw::hello(addr, &old, 1).await?;
    a.send(&RunnerFrame::TokenRefresh {}).await?;
    let new = match a.until(|f| matches!(f, ServerFrame::Token { .. })).await? {
        ServerFrame::Token { token, expires_at } => {
            assert!(expires_at.is_some());
            token
        }
        other => bail!("{other:?}"),
    };
    let runners = w.stores.runner();
    assert!(
        runners.resolve(&old).await?.is_some(),
        "both work until the ack"
    );
    assert!(runners.resolve(&new).await?.is_some_and(|r| r.pending));
    a.send(&RunnerFrame::TokenAck {}).await?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        runners.resolve(&old).await?.is_none(),
        "the old token is gone"
    );
    let r = runners
        .resolve(&new)
        .await?
        .ok_or_else(|| anyhow::anyhow!("new token"))?;
    assert_eq!(r.runner.id, id);
    assert!(!r.pending);
    w.db.teardown().await
}
