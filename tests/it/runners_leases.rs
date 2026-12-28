//! A runner's leases after the server ended one (roadmap Fáze 6): frames the runner queued for a
//! lease the server cancelled are dropped quietly — the connection stays open and another lease's
//! `finish` on it still lands — a heartbeat keeps `last_seen_at` moving, and frames sent while
//! the server was held up on the database are read before it ever calls the runner silent.

use crate::command_support;

use std::collections::BTreeSet;
use std::time::Duration;

use anyhow::{Context, Result};
use axum::http::Method;
use serde_json::json;

use switchyard::exec::Stream;
use switchyard::model::Scope;
use switchyard::runner::protocol::{PROTOCOL, RunnerFrame, ServerFrame};

use command_support::raw::{Raw, exited, raw_world, start_held, take_lease};
use command_support::runner::register;
use command_support::wait_run;

#[tokio::test]
async fn output_of_a_cancelled_lease_neither_closes_nor_loses_the_others() -> Result<()> {
    let (w, addr, token) = raw_world().await?;
    let (_, a_token) = register(&w, "a", Scope::Space, &["raw"]).await?;
    let (mut a, _) = Raw::hello(addr, &a_token, PROTOCOL).await?;
    let stopped = start_held(&w, &token).await;
    let first = take_lease(&mut a).await?;
    let kept = start_held(&w, &token).await;
    let second = take_lease(&mut a).await?;
    for lease in [first, second] {
        a.send(&RunnerFrame::Started { lease }).await?;
    }

    let (status, body) = w
        .json(
            Method::POST,
            &format!("/api/v1/runs/{stopped}/cancel"),
            Some(&token),
            None,
            None,
        )
        .await;
    assert!(status.is_success(), "{status} {body:?}");
    let cancel = a.until(|f| matches!(f, ServerFrame::Cancel { .. })).await?;
    assert_eq!(cancel, ServerFrame::Cancel { lease: first });

    // What a chatty command had queued before the runner saw the cancel: well past three refusals.
    for seq in 1..=10 {
        a.send(&RunnerFrame::Event {
            lease: first,
            seq,
            stream: Stream::Stdout,
            line: format!("late {seq}"),
        })
        .await?;
    }
    a.send(&RunnerFrame::Finish {
        lease: second,
        result: exited("kept"),
    })
    .await?;
    let done = wait_run(&w, &token, &kept, Duration::from_secs(5)).await;
    assert_eq!(done["status"], json!("succeeded"), "{done:?}");
    assert_eq!(done["value"], json!("kept"), "{done:?}");

    // Still open: a heartbeat still gets its answer (the ended lease is cancelled again).
    a.send(&RunnerFrame::Heartbeat {
        leases: BTreeSet::from([first]),
    })
    .await?;
    assert_eq!(a.recv().await?, ServerFrame::Cancel { lease: first });
    w.db.teardown().await
}

#[tokio::test]
async fn a_heartbeat_moves_last_seen() -> Result<()> {
    let (w, addr, _) = raw_world().await?;
    let (id, a_token) = register(&w, "a", Scope::Space, &[]).await?;
    let (mut a, _) = Raw::hello(addr, &a_token, PROTOCOL).await?;
    let last_seen = || async {
        w.stores
            .runner()
            .get(id)
            .await?
            .and_then(|r| r.last_seen_at)
            .context("last_seen_at after hello")
    };
    let at_hello = last_seen().await?;
    // Heartbeats as a runner sends them (200 ms; silence past the 1 s lease TTL closes it): one
    // past six of them writes `last_seen_at`.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        tokio::time::sleep(Duration::from_millis(200)).await;
        a.send(&RunnerFrame::Heartbeat {
            leases: BTreeSet::new(),
        })
        .await?;
        if last_seen().await? > at_hello {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "last_seen_at never moved past {at_hello}"
        );
    }
    w.db.teardown().await
}

/// A runner that ignores its output limit cannot fill `run_events`: the server stores at most the
/// command's `max_output_bytes` (4096 for `held`) per stream, one marker line past it, and says so
/// in `exec.truncated.events`; another stream keeps its own budget.
#[tokio::test]
async fn the_server_caps_live_output_per_stream() -> Result<()> {
    let (w, addr, token) = raw_world().await?;
    let (_, a_token) = register(&w, "a", Scope::Space, &["raw"]).await?;
    let (mut a, _) = Raw::hello(addr, &a_token, PROTOCOL).await?;
    let run_id = start_held(&w, &token).await;
    let lease = take_lease(&mut a).await?;
    a.send(&RunnerFrame::Started { lease }).await?;
    let line = "x".repeat(99);
    for seq in 1..=100 {
        a.send(&RunnerFrame::Event {
            lease,
            seq,
            stream: Stream::Stdout,
            line: line.clone(),
        })
        .await?;
    }
    a.send(&RunnerFrame::Event {
        lease,
        seq: 101,
        stream: Stream::Stderr,
        line: "still here".into(),
    })
    .await?;
    a.send(&RunnerFrame::Finish {
        lease,
        result: exited(""),
    })
    .await?;
    let done = wait_run(&w, &token, &run_id, Duration::from_secs(5)).await;
    assert_eq!(done["status"], json!("succeeded"), "{done:?}");

    let id = run_id.parse()?;
    let events = w.stores.run().events(id, 0, 1000).await?;
    let stdout: Vec<&String> = events
        .iter()
        .filter(|(_, s, _)| s == "stdout")
        .map(|(_, _, l)| l)
        .collect();
    let (kept, marker) = stdout.split_at(stdout.len() - 1);
    assert_eq!(kept.len(), 40, "4096 bytes of 100-byte lines");
    assert!(kept.iter().map(|l| l.len() + 1).sum::<usize>() <= 4096);
    assert_eq!(
        marker,
        ["… output truncated by the server after 4096 bytes"]
    );
    assert!(
        events
            .iter()
            .any(|(_, s, l)| s == "stderr" && l == "still here")
    );
    let (detail, _) = w
        .stores
        .run()
        .get(&switchyard::store::RunVisibility::All, id)
        .await?
        .context("run")?;
    assert_eq!(
        detail.exec.unwrap_or_default()["truncated"]["events"],
        json!(true)
    );
    w.db.teardown().await
}

/// The server's session loop waits on the database for a heartbeat (here: the run's row locked)
/// past the lease TTL while the runner goes on sending. Those frames wait in the socket; closing
/// on "silence" without reading them lost a `finish` the runner counted as sent, and its run
/// stayed open until its deadline (a flaky `timed_out` under a loaded CI database).
#[tokio::test]
async fn frames_sent_while_the_server_waited_on_the_database_are_not_lost() -> Result<()> {
    use sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};

    let (w, addr, token) = raw_world().await?;
    let (_, a_token) = register(&w, "a", Scope::Space, &["raw"]).await?;
    let (mut a, _) = Raw::hello(addr, &a_token, PROTOCOL).await?;
    let run_id = start_held(&w, &token).await;
    let lease = take_lease(&mut a).await?;
    a.send(&RunnerFrame::Started { lease }).await?;
    let until = tokio::time::Instant::now() + Duration::from_secs(10);
    while wait_run(&w, &token, &run_id, Duration::ZERO).await["status"] != json!("running") {
        assert!(tokio::time::Instant::now() < until, "never running");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let lock = w.db.conn.begin().await?;
    lock.execute(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT 1 FROM runs WHERE id = $1 FOR UPDATE",
        [run_id.parse::<uuid::Uuid>()?.into()],
    ))
    .await?;
    // Renewing the lease waits for the lock; the finish queues behind it.
    a.send(&RunnerFrame::Heartbeat {
        leases: BTreeSet::from([lease]),
    })
    .await?;
    a.send(&RunnerFrame::Finish {
        lease,
        result: exited("kept"),
    })
    .await?;
    tokio::time::sleep(command_support::runner::LEASE_TTL * 2).await;
    lock.rollback().await?;

    let done = wait_run(&w, &token, &run_id, Duration::from_secs(10)).await;
    assert_eq!(done["status"], json!("succeeded"), "{done:?}");
    assert_eq!(done["value"], json!("kept"), "{done:?}");
    w.db.teardown().await
}
