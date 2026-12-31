//! `GET /api/errors/events` and `/api/errors/count` (#67), the failures half: failed runs (not
//! cancelled, not succeeded), refused or missed firings and failed or refused deliveries. A user
//! sees their own personal runs and the space runs they may read, an `admin` every space event
//! and its own — never another user's personal run — and `SY_RETENTION_DAYS` removes them.

use anyhow::Result;
use axum::http::{Method, StatusCode};
use chrono::Utc;
use sea_orm::ConnectionTrait;
use serde_json::{Value, json};
use uuid::Uuid;

use switchyard::model::{Scope, Slug};
use switchyard::store::{
    DeliveryStatus, FiringStatus, HookWrite, NewDelivery, NewRun, RunFinish, RunOutcome, RunState,
    ScheduleWrite,
};

use crate::api_support::{self, Harness, setup};
use crate::errors_state::{get, names, set};

/// A run of `target` in `scope` that finished `minutes` ago. It started the earlier the later it
/// finished, so a list dated by the start (not by when it failed, #88) would come out reversed.
async fn run(
    h: &Harness,
    scope: Scope,
    initiator: Uuid,
    target: &str,
    status: RunState,
    errors: Option<Value>,
    minutes: i64,
) -> Result<Uuid> {
    let mut new = NewRun::for_tests(scope, Some(initiator), "ep");
    new.target_slug = target.parse()?;
    let finish = RunFinish {
        status,
        outcome: (status == RunState::Failed).then_some(RunOutcome::Error),
        errors,
        ..RunFinish::for_tests(RunOutcome::Ok)
    };
    let id = h.stores.run().create(&new, &finish, &[]).await?;
    h.db.conn
        .execute_unprepared(&format!(
            "UPDATE runs SET created_at = now() - interval '1 day' + interval '{minutes} minutes', \
             finished_at = now() - interval '{minutes} minutes' WHERE id = '{id}'"
        ))
        .await?;
    Ok(id)
}

async fn events_are(h: &Harness, cookie: &str, expected: &[&str]) -> Value {
    let page = get(h, cookie, "/api/errors/events").await;
    assert_eq!(names(&page), set(expected), "{page:#}");
    assert_eq!(page["total"], json!(expected.len()));
    let count = get(h, cookie, "/api/errors/count").await;
    assert_eq!(count["events"], page["total"], "{count:?}");
    page
}

/// The subjects of a page, in order.
fn order(page: &Value) -> Vec<String> {
    page["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|i| i["subject"].as_str().map(str::to_owned))
        .collect()
}

pub(crate) async fn triggers(h: &Harness) -> Result<()> {
    let hook = h
        .stores
        .hook()
        .create(
            &"the-hook".parse::<Slug>()?,
            &HookWrite {
                description: None,
                script: None,
                verify: serde_json::from_value(crate::trigger_support::github())?,
                limits: Default::default(),
                enabled: false,
            },
            None,
        )
        .await?;
    let schedule = h
        .stores
        .schedule()
        .create(
            &"the-schedule".parse::<Slug>()?,
            &ScheduleWrite {
                description: None,
                script: None,
                args: json!({}),
                cron: "0 * * * *".into(),
                timezone: "UTC".into(),
                next_run_at: None,
            },
            None,
        )
        .await?;
    let firings = h.stores.schedule();
    let at = |m: i64| Utc::now() - chrono::Duration::minutes(m);
    firings
        .record_firing(schedule.id, at(120), FiringStatus::Missed, None)
        .await?;
    firings
        .record_firing(schedule.id, at(60), FiringStatus::Skipped, None)
        .await?;
    for (n, status, error) in [
        (1, DeliveryStatus::Failed, Some("run failed: upstream 500")),
        (2, DeliveryStatus::Succeeded, None),
    ] {
        let id = h
            .stores
            .delivery()
            .insert(&NewDelivery {
                hook_id: hook.id,
                delivery_id: format!("d{n}"),
                event_type: Some("push".into()),
                headers: json!({}),
                body: json!({}),
                body_sha256: None,
            })
            .await?
            .unwrap_or_default();
        h.stores.delivery().finish(id, status, error).await?;
    }
    // Firings by when they fired, deliveries by when they ended (#88), not when they came in.
    h.db.conn
        .execute_unprepared(
            "UPDATE schedule_firings SET fired_at = now() - interval '90 minutes'; \
             UPDATE hook_deliveries SET received_at = now() - interval '1 day', \
                    finished_at = now() - interval '45 minutes'",
        )
        .await?;
    Ok(())
}

#[tokio::test]
async fn each_caller_sees_its_failures_and_retention_ends_them() -> Result<()> {
    let h = setup().await?;
    let (alice, a) = h.cookie_for(&["member"]).await?;
    let (bob, b) = h.cookie_for(&["member"]).await?;
    let admin_cookie = h.admin_cookie.clone();
    let missing =
        json!([{"kind": "missing_var", "message": "missing_var: variable \"K\" is not set"}]);
    run(
        &h,
        Scope::User(alice),
        alice,
        "a-own",
        RunState::Failed,
        Some(missing),
        10,
    )
    .await?;
    run(
        &h,
        Scope::User(alice),
        alice,
        "a-ok",
        RunState::Succeeded,
        None,
        9,
    )
    .await?;
    run(
        &h,
        Scope::User(alice),
        alice,
        "a-cancel",
        RunState::Cancelled,
        None,
        8,
    )
    .await?;
    run(
        &h,
        Scope::User(bob),
        bob,
        "b-own",
        RunState::Failed,
        None,
        7,
    )
    .await?;
    run(
        &h,
        Scope::Space,
        alice,
        "a-space",
        RunState::TimedOut,
        None,
        30,
    )
    .await?;
    run(
        &h,
        Scope::Space,
        bob,
        "b-space",
        RunState::Expired,
        None,
        20,
    )
    .await?;
    let lost = json!({"kind": "runner_lost", "message": "the runner holding the lease went away"});
    let admin_id = h.admin_id;
    run(
        &h,
        Scope::User(admin_id),
        admin_id,
        "adm-own",
        RunState::Interrupted,
        Some(lost),
        5,
    )
    .await?;
    triggers(&h).await?;

    let page = events_are(&h, &a, &["run:a-own", "run:a-space"]).await;
    let own = &page["items"][0];
    assert_eq!(own["subject"], "a-own");
    assert_eq!(own["code"], "missing_var");
    assert_eq!(own["status"], "failed");
    assert_eq!(own["scope"], "personal");
    assert_eq!(own["run_id"], own["id"]);
    events_are(&h, &b, &["run:b-own", "run:b-space"]).await;
    let page = events_are(
        &h,
        &admin_cookie,
        &[
            "run:adm-own",
            "run:a-space",
            "run:b-space",
            "firing:the-schedule",
            "delivery:the-hook",
        ],
    )
    .await;
    // Newest first, across the three tables.
    assert_eq!(
        order(&page),
        ["adm-own", "b-space", "a-space", "the-hook", "the-schedule"]
    );
    assert_eq!(page["items"][0]["code"], "runner_lost");
    assert_eq!(page["items"][3]["message"], "run failed: upstream 500");
    assert_eq!(page["items"][3]["event_type"], "push");
    assert_eq!(page["items"][4]["status"], "missed");

    // Retention: what is older than `SY_RETENTION_DAYS` is gone.
    h.db.conn
        .execute_unprepared(
            "UPDATE runs SET created_at = now() - interval '40 days' WHERE target_slug = 'a-own'",
        )
        .await?;
    switchyard::server::retention::sweep(&h.db.conn, 30).await;
    events_are(&h, &a, &["run:a-space"]).await;
    h.db.teardown().await
}

#[tokio::test]
async fn the_events_list_filters_sorts_and_pages() -> Result<()> {
    let h = setup().await?;
    let admin_cookie = h.admin_cookie.clone();
    let admin_id = h.admin_id;
    for (target, minutes) in [("e1", 50), ("e2", 40), ("e3", 30)] {
        run(
            &h,
            Scope::Space,
            admin_id,
            target,
            RunState::Failed,
            None,
            minutes,
        )
        .await?;
    }
    run(
        &h,
        h.admin_scope(),
        admin_id,
        "mine",
        RunState::Failed,
        None,
        35,
    )
    .await?;
    triggers(&h).await?;
    let all = get(&h, &admin_cookie, "/api/errors/events").await;
    let all = order(&all);
    assert_eq!(all, ["e3", "mine", "e2", "the-hook", "e1", "the-schedule"]);
    // Pages never overlap or skip.
    let mut paged = Vec::new();
    for offset in [0, 2, 4] {
        let page = get(
            &h,
            &admin_cookie,
            &format!("/api/errors/events?limit=2&offset={offset}"),
        )
        .await;
        assert_eq!(page["total"], 6);
        paged.extend(order(&page));
    }
    assert_eq!(paged, all);
    let page = get(&h, &admin_cookie, "/api/errors/events?order=asc&limit=1").await;
    assert_eq!(order(&page), ["the-schedule"]);
    let page = get(
        &h,
        &admin_cookie,
        "/api/errors/events?kind=firing&kind=delivery",
    )
    .await;
    assert_eq!(order(&page), ["the-hook", "the-schedule"]);
    let page = get(&h, &admin_cookie, "/api/errors/events?scope=personal").await;
    assert_eq!(order(&page), ["mine"]);
    let page = get(&h, &admin_cookie, "/api/errors/events?status=missed").await;
    assert_eq!(order(&page), ["the-schedule"]);
    let page = get(&h, &admin_cookie, "/api/errors/events?q=UPSTREAM%20500").await;
    assert_eq!(order(&page), ["the-hook"]);
    // Past the end, however far: an empty page, never a SQL error.
    for offset in [6, 1_000_000, i64::MAX.unsigned_abs()] {
        let page = get(
            &h,
            &admin_cookie,
            &format!("/api/errors/events?offset={offset}&limit=500"),
        )
        .await;
        assert_eq!(page["items"], json!([]), "{offset}");
        assert_eq!(
            (page["total"].clone(), page["offset"].clone()),
            (json!(6), json!(offset))
        );
    }
    let page = get(&h, &admin_cookie, "/api/errors/events?limit=0").await;
    assert_eq!(
        (page["total"].clone(), page["items"].clone()),
        (json!(6), json!([]))
    );
    for bad in ["tag=x", "sort=name", "status=cancelled", "kind=state"] {
        let (status, _) = api_support::with_cookie(
            &h,
            &admin_cookie,
            Method::GET,
            &format!("/api/errors/events?{bad}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    }
    h.db.teardown().await
}

/// A token never reaches the session-only section, restricted or not.
#[tokio::test]
async fn a_token_sees_nothing() -> Result<()> {
    let h = setup().await?;
    let (status, body) =
        crate::api_support::admin(&h, Method::POST, "/api/tokens", Some(json!({"label": "t"})))
            .await;
    assert_eq!(status, StatusCode::CREATED, "{body:?}");
    let token = body["token"].as_str().unwrap_or_default().to_owned();
    for path in [
        "/api/errors/state",
        "/api/errors/events",
        "/api/errors/count",
    ] {
        let (status, _) = api_support::bearer(&h, Method::GET, path, &token, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
    }
    h.db.teardown().await
}
