//! The runner protocol from a hand-driven client (roadmap Fáze 6, "Hotovo"): a frame about
//! another runner's lease is refused `unknown_lease` and never reaches the run, a second
//! connection is refused, an unknown or revoked token gets `401` without an upgrade, protocols 1
//! to 3 are unsupported (v4 is issue #51's) — recorded on the runner and shown in the Errors
//! section until an accepted `hello` (#88) —, a runner may not write the server's `input` stream, a lease no heartbeat renews ends `interrupted` (`runner_lost`), a lease the
//! server does not know (a restart, O2) is cancelled on `hello` and its stale frames never close
//! the connection, and a renewed token replaces the
//! old one only once acked (O3).

use crate::command_support;

use std::collections::BTreeSet;
use std::time::Duration;

use anyhow::{Result, bail};
use axum::http::Method;
use serde_json::json;
use uuid::Uuid;

use switchyard::exec::Stream;
use switchyard::model::Scope;
use switchyard::runner::protocol::{ErrorCode, PROTOCOL, RunnerFrame, ServerFrame};

use crate::nested_support::World;
use command_support::raw::{Raw, exited, raw_world, refused_status, start_held, take_lease};
use command_support::runner::{LEASE_TTL, register};
use command_support::wait_run;

/// Frames a runner queued for a lease the server forgot (a restart, a long outage) are refused
/// one by one but never close the connection — only another runner's lease counts.
#[tokio::test]
async fn stale_frames_for_a_forgotten_lease_do_not_close_the_connection() -> Result<()> {
    let (w, addr, _) = raw_world().await?;
    let (_, a_token) = register(&w, "a", Scope::Space, &["raw"]).await?;
    let (mut a, _) = Raw::hello(addr, &a_token, PROTOCOL).await?;
    let lease = Uuid::new_v4();
    for seq in 1..=5 {
        a.send(&RunnerFrame::Event {
            lease,
            seq,
            stream: Stream::Stdout,
            line: "queued before the restart".into(),
        })
        .await?;
        let reply = a.recv().await?;
        assert!(
            matches!(
                reply,
                ServerFrame::Error {
                    code: ErrorCode::UnknownLease,
                    ..
                }
            ),
            "{reply:?}"
        );
    }
    a.send(&RunnerFrame::Heartbeat {
        leases: BTreeSet::new(),
    })
    .await?;
    w.db.teardown().await
}

#[tokio::test]
async fn a_frame_about_another_runners_lease_is_refused() -> Result<()> {
    let (w, addr, token) = raw_world().await?;
    let (_, a_token) = register(&w, "a", Scope::Space, &["raw"]).await?;
    let (_, b_token) = register(&w, "b", Scope::Space, &["other"]).await?;
    let (mut a, welcome) = Raw::hello(addr, &a_token, PROTOCOL).await?;
    assert!(
        matches!(welcome, ServerFrame::Welcome { .. }),
        "{welcome:?}"
    );
    let run_id = start_held(&w, &token).await;
    let lease = take_lease(&mut a).await?;

    // A second connection of A is refused; B cannot touch A's lease.
    let (_, second) = Raw::hello(addr, &a_token, PROTOCOL).await?;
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
    let (mut b, _) = Raw::hello(addr, &b_token, PROTOCOL).await?;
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
        RunnerFrame::Turn {
            lease,
            report: Default::default(),
        },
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
    // The `input` stream is the server's own record of what it sent: never a runner's.
    a.send(&RunnerFrame::Event {
        lease,
        seq: 1,
        stream: Stream::Input,
        line: "forged".into(),
    })
    .await?;
    let reply = a.recv().await?;
    assert!(
        matches!(
            reply,
            ServerFrame::Error {
                code: ErrorCode::BadFrame,
                ..
            }
        ),
        "{reply:?}"
    );
    a.send(&RunnerFrame::Event {
        lease,
        seq: 2,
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
    assert_eq!(done["value"], json!("from a"), "{done:?}");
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
    assert!(!lines.to_string().contains("forged"), "{lines:?}");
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
    let (w, addr, _) = raw_world().await?;
    assert_eq!(refused_status(addr, "sy_runner_nope").await, Some(401));
    assert_eq!(refused_status(addr, "").await, Some(401));
    let (id, token) = register(&w, "gone", Scope::Space, &[]).await?;
    w.stores.runner().revoke(id).await?;
    assert_eq!(refused_status(addr, &token).await, Some(401));
    let (future, token) = register(&w, "future", Scope::Space, &[]).await?;
    // A v1 (before Fáze 7), v2 (before Fáze 8) or v3 (before issue #51's `setup` frame)
    // runner is refused: each was a breaking change.
    for old in [1, 2, 3] {
        let (_, reply) = Raw::hello(addr, &token, old).await?;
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
    }
    // A known runner's refused `hello` is recorded, and the Errors section says why it is not
    // connected (#88)...
    let refused = |w: &World, id| {
        let runner = w.stores.runner();
        async move { Ok::<_, anyhow::Error>(runner.get(id).await?.and_then(|r| r.refused)) }
    };
    let mut seen = None;
    for _ in 0..50 {
        seen = refused(&w, future).await?;
        if seen.is_some_and(|r| r.protocol == 3) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(seen.map(|r| r.protocol), Some(3));
    let (status, page) = w
        .json(
            Method::GET,
            "/api/errors/state?kind=runner",
            None,
            Some(&w.admin_cookie),
            None,
        )
        .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{page:?}");
    let item = page["items"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|i| i["name"] == json!("future"))
        .cloned()
        .unwrap_or_default();
    assert_eq!(item["code"], json!("protocol_refused"), "{page:#}");
    assert_eq!(
        item["message"],
        json!(format!(
            "refused: protocol v3 is older than the server's v{PROTOCOL}; upgrade the runner"
        )),
        "{item:#}"
    );
    // ...until a `hello` at the current protocol clears it.
    let (_, welcome) = Raw::hello(addr, &token, PROTOCOL).await?;
    assert!(
        matches!(welcome, ServerFrame::Welcome { .. }),
        "{welcome:?}"
    );
    assert_eq!(refused(&w, future).await?, None);
    w.db.teardown().await
}

/// An old daemon still holding the token of a connected runner records nothing (#88): its
/// refusal would outlive the good connection and show the runner as `protocol_refused`.
#[tokio::test]
async fn a_refused_hello_beside_a_live_connection_is_not_recorded() -> Result<()> {
    let (w, addr, _) = raw_world().await?;
    let (id, token) = register(&w, "upgraded", Scope::Space, &[]).await?;
    let (good, welcome) = Raw::hello(addr, &token, PROTOCOL).await?;
    assert!(
        matches!(welcome, ServerFrame::Welcome { .. }),
        "{welcome:?}"
    );
    let (_, reply) = Raw::hello(addr, &token, PROTOCOL - 1).await?;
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
    drop(good);
    for _ in 0..100 {
        if !w.state.hub.status(id).0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!w.state.hub.status(id).0, "the good daemon is gone");
    // The refused session has long ended; give a write it might make the time to land.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let runner = w.stores.runner().get(id).await?;
    assert_eq!(runner.and_then(|r| r.refused), None);
    w.db.teardown().await
}

#[tokio::test]
async fn a_lease_without_heartbeat_is_interrupted() -> Result<()> {
    let (w, addr, token) = raw_world().await?;
    let (_, a_token) = register(&w, "a", Scope::Space, &["raw"]).await?;
    let (mut a, _) = Raw::hello(addr, &a_token, PROTOCOL).await?;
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
    let (w, addr, _) = raw_world().await?;
    // What a runner reports after the server restarted (O2): leases this server never gave.
    let (_, a_token) = register(&w, "a", Scope::Space, &[]).await?;
    let ghost = Uuid::new_v4();
    let mut req_raw = Raw::hello(addr, &a_token, PROTOCOL).await?.0;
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
    let (w, addr, _) = raw_world().await?;
    let (id, old) = register(&w, "a", Scope::Space, &[]).await?;
    let (mut a, _) = Raw::hello(addr, &old, PROTOCOL).await?;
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
