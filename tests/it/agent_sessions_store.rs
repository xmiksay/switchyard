//! `store::AgentSessionStore` (roadmap Fáze 8) against Postgres: a session written with its first
//! run, a turn's cost split to the session, the run and the message's author (and so the author's
//! daily load), the queue cap, settling (why it ended, until when it may continue, a message
//! caught by the idle timeout queued again), claiming an ended session for one continuation — by
//! a message or by the server for the message the idle timeout caught — and retention.

use crate::common;

use anyhow::Result;
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use uuid::Uuid;

use switchyard::model::{MessageAuthor, NewSession, Posted, Scope, SessionPhase};
use switchyard::runner::protocol::TurnReport;
use switchyard::store::{NewRun, RunFinish, RunOutcome, Stores};

use common::ScratchDb;

async fn exec(db: &ScratchDb, sql: &str, values: Vec<sea_orm::Value>) -> Result<()> {
    db.conn
        .execute(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            sql,
            values,
        ))
        .await?;
    Ok(())
}

fn turn(cost: f64, text: &str) -> TurnReport {
    TurnReport {
        turn: 1,
        cost_usd: Some(cost),
        text: Some(text.into()),
        session_id: Some("sess-1".into()),
        ..TurnReport::default()
    }
}

#[tokio::test]
async fn a_session_from_start_to_purge() -> Result<()> {
    let db = ScratchDb::create().await?;
    db.migrate_up().await?;
    let (alice, bob) = (db.create_user().await?, db.create_user().await?);
    let stores = Stores::for_tests(db.conn.clone());
    let new_run = NewRun::for_tests(Scope::Space, Some(alice), "ep");
    let run = stores
        .run()
        .create(&new_run, &RunFinish::for_tests(RunOutcome::Ok), &[])
        .await?;
    let sessions = stores.agent_session();
    sessions
        .create(&NewSession {
            id: run,
            scope: Scope::Space,
            agent_slug: "chatty".into(),
            definition_digest: "d1".into(),
            draft: false,
            started_by: Some(alice),
            started_by_script: None,
            idle_timeout_ms: 2000,
            workspace_ttl_ms: 3_600_000,
            prompt: "hello".into(),
            author: MessageAuthor::user(Some(alice)),
        })
        .await?;
    let s = sessions.get(run).await?.expect("session");
    assert_eq!(
        (s.phase, s.current_run_id),
        (SessionPhase::Starting, Some(run))
    );
    assert_eq!(sessions.of_run(run).await?.map(|s| s.id), Some(run));
    // The run is live until the idle timeout below.
    let (live, over) = (
        "UPDATE runs SET status = 'running', outcome = NULL, finished_at = NULL WHERE id = $1",
        "UPDATE runs SET status = 'succeeded', outcome = 'ok', finished_at = now() WHERE id = $1",
    );
    exec(&db, live, vec![run.into()]).await?;

    sessions.record_turn(run, run, &turn(0.02, "one")).await?;
    let s = sessions.get(run).await?.expect("session");
    assert_eq!((s.phase, s.turns), (SessionPhase::WaitingInput, 1));
    assert!(s.idle_deadline_at.is_some());
    assert_eq!(s.cli_session_id.as_deref(), Some("sess-1"));

    // Bob's message opens turn 2 and pays for it.
    let Posted::Queued { message, seq } = sessions
        .post(run, &MessageAuthor::user(Some(bob)), "two")
        .await?
    else {
        panic!("queued")
    };
    assert_eq!(seq, 1);
    assert_eq!(
        sessions.next_pending(run).await?.map(|m| m.id),
        Some(message)
    );
    assert_eq!(sessions.deliver(run, message, run).await?, 2);
    sessions.record_turn(run, run, &turn(0.01, "two")).await?;
    let msgs = sessions.messages(run).await?;
    assert_eq!(msgs[0].cost_usd, Some(0.02));
    assert_eq!(msgs[1].cost_usd, Some(0.01));
    assert_eq!(stores.run().cost_of(run).await?, Some(0.03));
    let bobs = stores.run().agent_load(None, Some(bob), None).await?;
    assert!((bobs.spent_today - 0.01).abs() < 1e-9, "{bobs:?}");

    // At most ten undelivered messages.
    for i in 0..10 {
        let p = sessions
            .post(run, &MessageAuthor::user(Some(bob)), &format!("m{i}"))
            .await?;
        assert!(matches!(p, Posted::Queued { .. }), "{i}: {p:?}");
    }
    assert_eq!(
        sessions
            .post(run, &MessageAuthor::user(Some(bob)), "x")
            .await?,
        Posted::Busy
    );
    // One of them reaches the process just as the idle timeout closes its stdin.
    let caught = sessions.next_pending(run).await?.expect("pending");
    sessions.deliver(run, caught.id, run).await?;
    // A message the process never got goes back to the queue (then reaches it after all).
    sessions.undeliver(caught.id).await?;
    assert_eq!(
        sessions.next_pending(run).await?.map(|m| m.id),
        Some(caught.id),
        "undelivered"
    );
    sessions.deliver(run, caught.id, run).await?;
    sessions.set_ended_by(run, "idle").await?;
    let (runner, _) = stores
        .runner()
        .create(
            "r",
            Scope::Space,
            &Default::default(),
            None,
            std::time::Duration::from_secs(60),
        )
        .await?;
    exec(
        &db,
        "UPDATE runs SET runner_id = $1 WHERE id = $2",
        vec![runner.id.into(), run.into()],
    )
    .await?;
    // Its run is over before the session settled: a message would reach no process.
    exec(&db, over, vec![run.into()]).await?;
    assert_eq!(
        sessions
            .post(run, &MessageAuthor::user(Some(alice)), "late")
            .await?,
        Posted::Busy,
        "retry once it settled"
    );
    assert_eq!(sessions.settle(Some(run)).await?, vec![run]);
    let s = sessions.get(run).await?.expect("session");
    assert_eq!(s.phase, SessionPhase::Ended);
    assert_eq!(s.ended_by.as_deref(), Some("idle"));
    assert_eq!(s.runner_id, Some(runner.id));
    assert!(s.resumable_until.is_some());
    assert_eq!(
        sessions.next_pending(run).await?.map(|m| m.id),
        Some(caught.id),
        "queued again"
    );
    assert!(sessions.settle(None).await?.is_empty(), "settled once");

    // The server claims it for that message (auto-continue) once; a racing message just queues.
    exec(
        &db,
        "DELETE FROM agent_messages WHERE session_id = $1 AND delivered_at IS NULL AND id <> $2",
        vec![run.into(), caught.id.into()],
    )
    .await?;
    let window = s.resumable_until;
    assert_eq!(
        sessions.claim_queued(run, Uuid::new_v4()).await?,
        None,
        "not its oldest"
    );
    let claimed = sessions.claim_queued(run, caught.id).await?;
    assert_eq!(claimed, Some(Some(run)), "the run it had");
    assert_eq!(sessions.claim_queued(run, caught.id).await?, None, "once");
    assert!(matches!(
        sessions
            .post(run, &MessageAuthor::user(Some(alice)), "racing")
            .await?,
        Posted::Queued { .. }
    ));
    sessions.release_claim(run, Some(run)).await?;
    let s = sessions.get(run).await?.expect("session");
    assert_eq!(s.phase, SessionPhase::Ended);
    assert_eq!(s.resumable_until, window, "released as it was");
    assert_eq!(
        sessions.next_pending(run).await?.map(|m| m.id),
        Some(caught.id),
        "still queued"
    );
    // A message first: its continuation takes the queued one too, and the server claims nothing.
    let Posted::Continue {
        message,
        previous_run,
        ..
    } = sessions
        .post(run, &MessageAuthor::user(Some(bob)), "first")
        .await?
    else {
        panic!("continue")
    };
    assert_eq!(sessions.claim_queued(run, caught.id).await?, None);
    sessions.undo_continue(run, message, previous_run).await?;

    // An ended session is claimed by one message; the next one just queues.
    exec(
        &db,
        "DELETE FROM agent_messages WHERE session_id = $1 AND delivered_at IS NULL",
        vec![run.into()],
    )
    .await?;
    let before = sessions.get(run).await?.expect("session");
    let window = before.resumable_until;
    let Posted::Continue {
        message,
        previous_run,
        ..
    } = sessions
        .post(run, &MessageAuthor::user(Some(bob)), "again")
        .await?
    else {
        panic!("continue")
    };
    assert_eq!(previous_run, before.current_run_id, "the locked row's run");
    assert!(previous_run.is_some());
    assert!(
        sessions.settle(None).await?.is_empty(),
        "the sweep leaves a claimed session alone"
    );
    assert_eq!(
        sessions.get(run).await?.expect("session").phase,
        SessionPhase::Starting
    );
    assert!(matches!(
        sessions
            .post(run, &MessageAuthor::user(Some(alice)), "too")
            .await?,
        Posted::Queued { .. }
    ));
    sessions.undo_continue(run, message, previous_run).await?;
    let s = sessions.get(run).await?.expect("session");
    assert_eq!(s.phase, SessionPhase::Ended);
    assert_eq!(s.ended_by.as_deref(), Some("idle"));
    assert_eq!(s.current_run_id, Some(run), "its run stays");
    assert_eq!(
        s.resumable_until, window,
        "the window is put back as it was"
    );

    // A claim nothing attaches a run to or undoes (a crash in between) is ended again by the
    // sweep once its grace is over, with the reason and window it had.
    exec(
        &db,
        "DELETE FROM agent_messages WHERE session_id = $1 AND delivered_at IS NULL",
        vec![run.into()],
    )
    .await?;
    assert!(matches!(
        sessions
            .post(run, &MessageAuthor::user(Some(bob)), "orphan")
            .await?,
        Posted::Continue { .. }
    ));
    exec(
        &db,
        "UPDATE agent_sessions SET updated_at = now() - interval '3 minutes' WHERE id = $1",
        vec![run.into()],
    )
    .await?;
    assert_eq!(sessions.settle(None).await?, vec![run]);
    let s = sessions.get(run).await?.expect("session");
    assert_eq!(s.phase, SessionPhase::Ended);
    assert_eq!(s.ended_by.as_deref(), Some("idle"));
    assert_eq!(s.current_run_id, Some(run));
    assert_eq!(s.resumable_until, window, "the window is not stretched");
    let Posted::Continue { message, .. } = sessions
        .post(run, &MessageAuthor::user(Some(alice)), "later")
        .await?
    else {
        panic!("it may continue again")
    };
    sessions.undo_continue(run, message, previous_run).await?;

    // Retention never takes a session that may still continue.
    exec(
        &db,
        "UPDATE agent_sessions SET updated_at = now() - interval '3 days' WHERE id = $1",
        vec![run.into()],
    )
    .await?;
    assert_eq!(sessions.purge(1).await?, 0, "still resumable");

    // Past its workspace's lifetime it does not continue.
    exec(
        &db,
        "UPDATE agent_sessions SET resumable_until = now() - interval '1 second' WHERE id = $1",
        vec![run.into()],
    )
    .await?;
    assert_eq!(
        sessions
            .post(run, &MessageAuthor::user(Some(bob)), "late")
            .await?,
        Posted::NotResumable
    );

    // Retention: an ended session untouched past the window goes with its messages.
    exec(
        &db,
        "UPDATE agent_sessions SET updated_at = now() WHERE id = $1",
        vec![run.into()],
    )
    .await?;
    assert_eq!(sessions.purge(1).await?, 0, "touched recently");
    exec(
        &db,
        "UPDATE agent_sessions SET updated_at = now() - interval '3 days' WHERE id = $1",
        vec![run.into()],
    )
    .await?;
    assert_eq!(sessions.purge(0).await?, 0, "0 keeps everything");
    assert_eq!(sessions.purge(1).await?, 1);
    assert!(sessions.messages(run).await?.is_empty());
    assert!(sessions.get(Uuid::new_v4()).await?.is_none());
    db.teardown().await
}
