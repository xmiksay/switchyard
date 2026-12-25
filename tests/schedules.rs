//! Fáze 3 "Hotovo": a schedule across a restart (nothing lost, nothing doubled), no catch-up,
//! overlap, "run now" and a personal schedule's owner gate — `scheduler::tick` with an explicit
//! `now`.

mod common;
mod fixture;
mod nested_support;
mod trigger_support;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use chrono::{DateTime, Duration, Utc};
use sea_orm::ConnectionTrait;
use serde_json::{Value, json};

use switchyard::server::triggers::{self, scheduler::tick};

use nested_support::slug;
use trigger_support::{TWorld, world};

/// An enabled space schedule every minute over `script`.
async fn schedule(w: &TWorld, name: &str, script: &str, args: Value) -> Value {
    let (status, view) = w
        .json(
            Method::POST,
            "/api/schedules",
            None,
            Some(&w.admin_cookie),
            Some(
                json!({"slug": name, "scope": "space", "script": script, "args": args,
                        "cron": "* * * * *", "timezone": "Europe/Prague", "enabled": true}),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{view:?}");
    view
}

/// Pins the schedule's next due time to `at`.
async fn due_at(w: &TWorld, name: &str, at: DateTime<Utc>) {
    w.db.conn
        .execute(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "UPDATE schedules SET next_run_at = $2 WHERE slug = $1",
            [name.into(), at.into()],
        ))
        .await
        .expect("update");
}

async fn firings(w: &TWorld, name: &str) -> Vec<switchyard::store::FiringRecord> {
    let s = w.stores.schedule().get(&slug(name)).await.unwrap().unwrap();
    w.stores.schedule().firings(s.id, 100).await.unwrap()
}

fn minute(t: DateTime<Utc>) -> DateTime<Utc> {
    use chrono::{DurationRound, TimeDelta};
    t.duration_trunc(TimeDelta::minutes(1)).unwrap() + Duration::minutes(1)
}

#[tokio::test]
async fn a_firing_is_never_doubled_across_ticks_or_a_restart() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    schedule(&w, "every", "needs-n", json!({"n": 7})).await;
    let due = minute(Utc::now());
    due_at(&w, "every", due).await;
    let t = due + Duration::seconds(5);

    let mut first = tick(&w.state, t).await?;
    assert_eq!(first.started.len(), 1);
    let run = first.started[0].wait(None).await.expect("a result");
    assert_eq!(run.value, Some(json!(7)));
    assert_eq!(tick(&w.state, t).await?.started.len(), 0);

    // A restart: leftovers interrupted, firings recovered, the same instant ticked again.
    switchyard::server::runs_supervisor::interrupt_leftovers(&w.stores.run()).await;
    triggers::recover(&w.stores).await;
    let again = tick(&w.state, t).await?;
    assert_eq!((again.started.len(), again.missed), (0, 0));
    let all = firings(&w, "every").await;
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].status, "started");
    let s = w
        .stores
        .schedule()
        .get(&slug("every"))
        .await?
        .expect("schedule");
    assert_eq!(s.next_run_at, Some(due + Duration::minutes(1)));
    let detail = w.run(all[0].run_id.expect("run")).await;
    assert_eq!(
        detail.summary.channel,
        switchyard::store::RunChannel::Schedule
    );
    assert_eq!(detail.trigger_event_id, Some(all[0].id));
    Ok(())
}

#[tokio::test]
async fn an_outage_records_one_missed_firing_and_does_not_catch_up() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    schedule(&w, "every", "echo", json!({})).await;
    let due = minute(Utc::now()) - Duration::hours(3);
    due_at(&w, "every", due).await;
    let now = due + Duration::hours(3) + Duration::seconds(10);
    let report = tick(&w.state, now).await?;
    assert_eq!((report.started.len(), report.missed), (0, 1));
    let s = w
        .stores
        .schedule()
        .get(&slug("every"))
        .await?
        .expect("schedule");
    assert!(s.next_run_at.expect("still enabled") > now);
    assert_eq!(tick(&w.state, now).await?.missed, 0);
    let all = firings(&w, "every").await;
    assert_eq!((all.len(), all[0].status.as_str()), (1, "missed"));
    assert_eq!(all[0].run_id, None);
    Ok(())
}

#[tokio::test]
async fn an_overlapping_firing_is_skipped_also_for_run_now() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    schedule(&w, "slowly", "slow", json!({})).await;
    let due = minute(Utc::now());
    due_at(&w, "slowly", due).await;
    let mut first = tick(&w.state, due + Duration::seconds(1)).await?;
    assert_eq!(first.started.len(), 1);

    // The next due time comes while the slow run still runs.
    let next = due + Duration::minutes(1);
    let second = tick(&w.state, next + Duration::seconds(1)).await?;
    assert_eq!((second.started.len(), second.skipped), (0, 1));
    let (status, _) = w
        .json(
            Method::POST,
            "/api/schedules/slowly/run",
            None,
            Some(&w.admin_cookie),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);

    first.started[0].wait(None).await.expect("ended");
    let (status, body) = w
        .json(
            Method::POST,
            "/api/schedules/slowly/run",
            None,
            Some(&w.admin_cookie),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body:?}");
    let statuses: Vec<String> = firings(&w, "slowly")
        .await
        .into_iter()
        .map(|f| f.status)
        .collect();
    assert_eq!(statuses.iter().filter(|s| *s == "skipped").count(), 2);
    assert!(statuses.contains(&"manual".to_owned()));
    Ok(())
}

#[tokio::test]
async fn a_personal_schedule_of_a_disabled_owner_is_refused() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    let (owner, cookie) = w.cookie(&["member"]).await?;
    let mine =
        trigger_support::script(switchyard::model::Scope::User(owner), "mine", "1", &[], &[]);
    w.stores.script().create(&mine, &Default::default()).await?;
    let (status, view) = w
        .json(
            Method::POST,
            "/api/schedules",
            None,
            Some(&cookie),
            Some(
                json!({"slug": "own", "script": "mine", "cron": "*/5 * * * *",
                        "enabled": true}),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{view:?}");
    w.stores.user().set_disabled(owner, true).await?;
    let due = minute(Utc::now());
    due_at(&w, "own", due).await;
    let report = tick(&w.state, due).await?;
    assert_eq!((report.started.len(), report.refused), (0, 1));
    let all = firings(&w, "own").await;
    assert_eq!(all[0].status, "refused");
    assert!(all[0].error.as_deref().is_some_and(|e| e.contains("owner")));
    Ok(())
}

#[tokio::test]
async fn the_cron_and_its_zone_are_checked_and_previewed() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    for (cron, tz) in [("0 */5 * * * *", "UTC"), ("* * * * *", "Mars/Base")] {
        let (status, _) = w
            .json(
                Method::POST,
                "/api/schedules",
                None,
                Some(&w.admin_cookie),
                Some(json!({"slug": "bad", "scope": "space", "script": "echo",
                            "cron": cron, "timezone": tz})),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{cron} {tz}");
    }
    let (status, times) = w
        .json(
            Method::GET,
            "/api/schedules/preview?cron=0%209%20*%20*%201-5&tz=Europe/Prague",
            None,
            Some(&w.admin_cookie),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(times.as_array().map(Vec::len), Some(5));
    // A schedule's arguments must fit its script.
    let (status, body) = w
        .json(
            Method::POST,
            "/api/schedules",
            None,
            Some(&w.admin_cookie),
            Some(json!({"slug": "n", "scope": "space", "script": "needs-n",
                        "args": {"n": "x"}, "cron": "* * * * *", "enabled": true})),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body:?}");
    Ok(())
}
