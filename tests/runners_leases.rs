//! A runner's leases after the server ended one (roadmap Fáze 6): frames the runner queued for a
//! lease the server cancelled are dropped quietly — the connection stays open and another lease's
//! `finish` on it still lands — and a heartbeat keeps `last_seen_at` moving. Skipped without
//! `TEST_DATABASE_URL`.

mod command_support;
mod common;
mod fixture;
mod nested_support;
mod trigger_support;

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
    let Some((w, addr, token)) = raw_world().await? else {
        return Ok(());
    };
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
    let Some((w, addr, _)) = raw_world().await? else {
        return Ok(());
    };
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
