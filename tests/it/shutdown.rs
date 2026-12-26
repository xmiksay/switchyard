//! The shutdown sequence of `switchyard serve` (Fáze H): on the shutdown signal (`state.shutdown`,
//! what a lost leader lock fires; SIGTERM and ctrl-c end the same wait) the tasks acting for the
//! leader are aborted, every runner gets a `cancel` for each lease it holds, and the server stops
//! within its drain cap.

use crate::command_support;

use std::collections::BTreeSet;
use std::time::Duration;

use anyhow::{Context, Result};

use switchyard::cli::serve::{Stopping, serve_until};
use switchyard::model::Scope;
use switchyard::runner::protocol::{PROTOCOL, RunnerFrame, ServerFrame};

use command_support::raw::{Raw, raw_world, start_held, take_lease};
use command_support::runner::register;

#[tokio::test]
async fn a_shutdown_cancels_leases_and_stops_the_acting_tasks() -> Result<()> {
    let (w, _, token) = raw_world().await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let acting: Vec<_> = (0..2)
        .map(|_| tokio::spawn(std::future::pending::<()>()))
        .collect();
    let shutdown = w.state.shutdown.clone();
    let signal = async move { shutdown.notified().await };
    let server = tokio::spawn(serve_until(
        listener,
        w.router.clone(),
        signal,
        Stopping {
            acting: acting.iter().map(|t| t.abort_handle()).collect(),
            hub: w.state.hub.clone(),
            drain: Duration::from_secs(2),
        },
    ));

    let (_, runner_token) = register(&w, "a", Scope::Space, &["raw"]).await?;
    let (mut a, _) = Raw::hello(addr, &runner_token, PROTOCOL).await?;
    start_held(&w, &token).await;
    let lease = take_lease(&mut a).await?;
    a.send(&RunnerFrame::Started { lease }).await?;
    for task in &acting {
        assert!(!task.is_finished());
    }

    // Renewed just now, so the 1 s lease TTL cannot be what cancels it below.
    a.send(&RunnerFrame::Heartbeat {
        leases: BTreeSet::from([lease]),
    })
    .await?;
    w.state.shutdown.notify_one();
    let cancel = tokio::time::timeout(
        Duration::from_millis(500),
        a.until(|f| matches!(f, ServerFrame::Cancel { .. })),
    )
    .await
    .context("no cancel right after the shutdown")??;
    assert_eq!(cancel, ServerFrame::Cancel { lease });
    for task in acting {
        let ended = tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .context("an acting task outlived the shutdown")?;
        assert!(ended.is_err_and(|e| e.is_cancelled()));
    }
    // The open runner connection does not hold the server past its drain cap.
    tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .context("the server outlived its drain cap")???;
    w.db.teardown().await
}
