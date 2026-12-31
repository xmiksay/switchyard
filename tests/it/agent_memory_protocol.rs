//! Protocol v5's memory frames from a hand-driven runner (issue #65): the lease carries the
//! memory as of the run's start (versions, index, instruction; none when memory is off), each
//! `memory` frame is answered by one `memory_ack` in order — stored, merged with the stored text
//! sent back, masked, refused —, a frame for another runner's lease is refused `unknown_lease`
//! and stores nothing, every frame sent before `finish` is stored, and a draft's test run writes
//! to its draft's layer.

use crate::command_support::raw::{Raw, exited, raw_world};
use crate::command_support::runner::register;
use crate::command_support::{TOKEN, wait_run};
use crate::memory_support::{live, md, pending_version, put, spec};
use crate::nested_support::World;

use std::collections::BTreeSet;
use std::time::Duration;

use anyhow::{Result, bail};
use axum::http::{Method, StatusCode};
use serde_json::json;
use uuid::Uuid;

use switchyard::agent::memory::{MemoryLimits, MemoryRefusal};
use switchyard::model::{MemoryAuthor, MemoryView, Scope};
use switchyard::runner::protocol::{
    AgentJob, ErrorCode, JobMain, MemoryAck, MemoryChange, MemoryOutcome, MemorySync, PROTOCOL,
    RunnerFrame, ServerFrame,
};

use crate::common::versions;

/// Approves space agent `name` on label `raw`, naming the space variable `TOKEN`.
async fn agent(w: &World, name: &str, memory: MemoryLimits) -> Result<()> {
    let mut s = spec("raw");
    s.vars = BTreeSet::from(["TOKEN".to_owned()]);
    s.memory = Some(memory);
    versions::put(&w.stores, w.admin_id, vec![versions::agent(name, &s)]).await
}

async fn start(w: &World, token: &str, name: &str) -> Result<String> {
    let (status, body) = w
        .json(
            Method::POST,
            &format!("/api/v1/agents/{name}?wait=0"),
            Some(token),
            None,
            Some(json!({})),
        )
        .await;
    if status != StatusCode::ACCEPTED {
        bail!("{status} {body:?}");
    }
    Ok(body["run_id"].as_str().unwrap_or_default().to_owned())
}

/// The next lease and its agent job.
async fn lease(raw: &mut Raw) -> Result<(Uuid, AgentJob)> {
    match raw
        .until(|f| matches!(f, ServerFrame::Lease { .. }))
        .await?
    {
        ServerFrame::Lease {
            lease,
            main: JobMain::Agent(job),
            ..
        } => Ok((lease, job)),
        other => bail!("{other:?}"),
    }
}

/// Sends one sync (after a heartbeat, so the 1 s lease lives) and returns its ack.
async fn sync(
    raw: &mut Raw,
    lease: Uuid,
    seq: u64,
    file: &str,
    base: Option<i64>,
    change: MemoryChange,
) -> Result<MemoryAck> {
    raw.send(&RunnerFrame::Heartbeat {
        leases: BTreeSet::from([lease]),
    })
    .await?;
    let sync = MemorySync {
        seq,
        file: file.to_owned(),
        base,
        change,
    };
    raw.send(&RunnerFrame::Memory { lease, sync }).await?;
    match raw
        .until(|f| matches!(f, ServerFrame::MemoryAck { .. }))
        .await?
    {
        ServerFrame::MemoryAck { lease: l, ack } if l == lease => Ok(ack),
        other => bail!("{other:?}"),
    }
}

fn put_(content: &str) -> MemoryChange {
    MemoryChange::Put {
        content: content.to_owned(),
    }
}

fn refused(reason: MemoryRefusal) -> MemoryOutcome {
    MemoryOutcome::Refused {
        reason,
        message: reason.message().to_owned(),
    }
}

#[tokio::test]
async fn memory_frames_are_stored_merged_masked_and_refused_in_order() -> Result<()> {
    let (w, addr, _) = raw_world().await?;
    let limits = MemoryLimits {
        max_files: 3,
        max_bytes: 4096,
    };
    agent(&w, "memo", limits).await?;
    let other = MemoryAuthor::Run(Uuid::new_v4());
    put(
        &w.stores,
        &live("memo"),
        "notes",
        None,
        &md("Deploy", "migrate first"),
        other,
    )
    .await?;
    let (_, a_token) = register(&w, "a", Scope::Space, &["raw"]).await?;
    let (_, b_token) = register(&w, "b", Scope::Space, &["elsewhere"]).await?;
    // Every user before `hello`: a password hash blocks the test's runtime, and a runner silent
    // past the 1 s lease TTL is closed.
    let (_, caller) = w
        .user_token(&["member", "agent.memo.call", "agent.memo.read"])
        .await?;
    let (mut a, _) = Raw::hello(addr, &a_token, PROTOCOL).await?;
    let (mut b, _) = Raw::hello(addr, &b_token, PROTOCOL).await?;
    let run_id = start(&w, &caller, "memo").await?;
    let (lease, job) = lease(&mut a).await?;

    let memory = job.memory.clone().expect("memory is on");
    assert_eq!(memory.files["notes"].version, 1);
    assert_eq!(memory.files["notes"].content, md("Deploy", "migrate first"));
    assert!(
        memory.index.contains("notes.md — Deploy"),
        "{}",
        memory.index
    );
    assert!(memory.instruction.contains("at most 3 files"));
    assert_eq!((memory.max_files, memory.max_bytes), (3, 4096));
    a.send(&RunnerFrame::Started { lease }).await?;

    let ack = sync(&mut a, lease, 1, "fresh", None, put_(&md("Fresh", "x"))).await?;
    assert_eq!((ack.seq, ack.file.as_str()), (1, "fresh"));
    assert_eq!(
        ack.outcome,
        MemoryOutcome::Stored {
            version: 1,
            conflict: false,
            content: None
        }
    );
    // Another run changed `notes` since this one started: merged, the stored text comes back.
    put(
        &w.stores,
        &live("memo"),
        "notes",
        Some(1),
        &md("Deploy", "restart after"),
        other,
    )
    .await?;
    let ack = sync(
        &mut a,
        lease,
        2,
        "notes",
        Some(1),
        put_(&md("Deploy!", "migrate first, then")),
    )
    .await?;
    let MemoryOutcome::Stored {
        version,
        conflict,
        content: Some(merged),
    } = ack.outcome
    else {
        bail!("{:?}", ack.outcome);
    };
    assert_eq!((version, conflict), (3, true));
    assert!(
        merged.starts_with("# Deploy!\n<<<<<<< stored\nrestart after\n=======\n"),
        "{merged}"
    );
    assert!(
        merged.ends_with(&format!(">>>>>>> run {run_id}\n")),
        "{merged}"
    );
    // The same sync again (its ack lost): the same ack, applied once — no nested merge.
    let again = sync(
        &mut a,
        lease,
        2,
        "notes",
        Some(1),
        put_(&md("Deploy!", "migrate first, then")),
    )
    .await?;
    let replayed = MemoryOutcome::Stored {
        version: 3,
        conflict: true,
        content: Some(merged.clone()),
    };
    assert_eq!((again.seq, again.outcome), (2, replayed));
    let ack = sync(
        &mut a,
        lease,
        3,
        "creds",
        None,
        put_(&md("Creds", &format!("token {TOKEN}"))),
    )
    .await?;
    assert_eq!(
        ack.outcome,
        MemoryOutcome::Stored {
            version: 1,
            conflict: false,
            content: Some(md("Creds", "token ***")),
        },
        "masked against the run's variables"
    );
    let refusals = [
        ("Bad", put_(&md("B", "")), MemoryRefusal::BadSlug),
        ("plain", put_("no brief"), MemoryRefusal::BadH1),
        ("four", put_(&md("Four", "")), MemoryRefusal::TooManyFiles),
    ];
    for (seq, (file, change, reason)) in (4..).zip(refusals) {
        let ack = sync(&mut a, lease, seq, file, None, change).await?;
        assert_eq!((ack.seq, ack.outcome), (seq, refused(reason)));
    }

    // Another runner cannot write this lease's memory.
    b.send(&RunnerFrame::Memory {
        lease,
        sync: MemorySync {
            seq: 1,
            file: "intruder".into(),
            base: None,
            change: put_(&md("I", "")),
        },
    })
    .await?;
    let reply = b.recv().await?;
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

    // Frames sent right before `finish` are stored with the run.
    a.send(&RunnerFrame::Memory {
        lease,
        sync: MemorySync {
            seq: 7,
            file: "fresh".into(),
            base: Some(1),
            change: MemoryChange::Delete,
        },
    })
    .await?;
    a.send(&RunnerFrame::Finish {
        lease,
        result: exited(""),
    })
    .await?;
    wait_run(&w, &caller, &run_id, Duration::from_secs(10)).await;
    let files: Vec<String> = w
        .stores
        .memory()
        .snapshot(&live("memo"))
        .await?
        .into_iter()
        .map(|f| f.file)
        .collect();
    assert_eq!(files, ["creds", "notes"], "fresh deleted, no intruder");
    w.db.teardown().await
}

#[tokio::test]
async fn memory_off_sends_none_and_refuses_every_frame() -> Result<()> {
    let (w, addr, _) = raw_world().await?;
    let off = MemoryLimits {
        max_files: 0,
        max_bytes: 0,
    };
    agent(&w, "forgetful", off).await?;
    let (_, a_token) = register(&w, "a", Scope::Space, &["raw"]).await?;
    let (_, caller) = w.user_token(&["member", "agent.forgetful.call"]).await?;
    let (mut a, _) = Raw::hello(addr, &a_token, PROTOCOL).await?;
    start(&w, &caller, "forgetful").await?;
    let (lease, job) = lease(&mut a).await?;
    assert!(job.memory.is_none());
    let ack = sync(&mut a, lease, 1, "notes", None, put_(&md("N", ""))).await?;
    assert_eq!(ack.outcome, refused(MemoryRefusal::Disabled));
    let ack = sync(&mut a, lease, 2, "notes", Some(1), MemoryChange::Delete).await?;
    assert_eq!(ack.outcome, refused(MemoryRefusal::Disabled));
    a.send(&RunnerFrame::Finish {
        lease,
        result: exited(""),
    })
    .await?;
    w.db.teardown().await
}

#[tokio::test]
async fn a_drafts_test_run_writes_to_its_layer() -> Result<()> {
    let (w, addr, _) = raw_world().await?;
    let mut body = serde_json::to_value(spec("raw"))?;
    body["slug"] = json!("drafted");
    body["scope"] = json!("space");
    let (status, made) = w
        .json(
            Method::POST,
            "/api/agents",
            None,
            Some(&w.admin_cookie),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{made:?}");
    let version = pending_version(&w.db.conn, "agent", "drafted").await?;
    let (_, a_token) = register(&w, "a", Scope::Space, &["raw"]).await?;
    let (mut a, _) = Raw::hello(addr, &a_token, PROTOCOL).await?;

    let test = w.json(
        Method::POST,
        "/api/agents/drafted/test",
        None,
        Some(&w.admin_cookie),
        Some(json!({})),
    );
    let drive = async {
        let (lease, job) = lease(&mut a).await?;
        anyhow::ensure!(job.memory.is_some(), "a draft's run has memory");
        let ack = sync(&mut a, lease, 1, "notes", None, put_(&md("Draft", "only"))).await?;
        anyhow::ensure!(
            matches!(ack.outcome, MemoryOutcome::Stored { version: 1, .. }),
            "{:?}",
            ack.outcome
        );
        a.send(&RunnerFrame::Finish {
            lease,
            result: exited(""),
        })
        .await?;
        anyhow::Ok(())
    };
    let ((status, ran), driven) = tokio::join!(test, drive);
    driven?;
    assert!(status.is_success(), "{status} {ran:?}");
    let layer = MemoryView {
        layer: Some(switchyard::model::DraftLayer {
            version,
            author: Some(w.admin_id),
        }),
        ..live("drafted")
    };
    let store = w.stores.memory();
    assert_eq!(store.snapshot(&layer).await?.len(), 1);
    assert!(
        store.snapshot(&live("drafted")).await?.is_empty(),
        "live memory untouched"
    );
    w.db.teardown().await
}
