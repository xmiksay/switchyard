//! Fáze 3: a delivery's run (`event()`, the script package, `channel = hook`), retry only before
//! the first write (T7), recovery after a restart, and who reads a space hook's runs.

use crate::nested_support;
use crate::trigger_support;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use sea_orm::ConnectionTrait;
use serde_json::{Value, json};

use switchyard::server::triggers::{self, dispatcher::drain};
use switchyard::store::{NewDelivery, NewRun, RunChannel, RunState};

use trigger_support::world;

#[tokio::test]
async fn a_delivery_runs_the_script_with_its_event() -> Result<()> {
    let w = world().await?;
    w.space_hook("gh", "echo", json!({})).await;
    let (status, _) = w.deliver_signed("gh", "d-1", json!({"ref": "main"})).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(drain(&w.state).await, 1);

    let d = &w.deliveries("gh").await[0];
    assert_eq!((d.status.as_str(), d.attempts), ("succeeded", 1));
    let run = w.run(d.run_id.expect("a run")).await;
    assert_eq!(run.summary.channel, RunChannel::Hook);
    assert_eq!(run.summary.endpoint_slug, None);
    assert_eq!(run.summary.target_slug.as_str(), "echo");
    assert_eq!(run.caller_id, "gh");
    assert_eq!(run.summary.initiator_user_id, None);
    assert_eq!(run.trigger_event_id, Some(d.id));
    let event = run.output_redacted.expect("a value");
    assert_eq!(event["type"], "push");
    assert_eq!(event["delivery_id"], "d-1");
    assert_eq!(event["body"], json!({"ref": "main"}));
    // Only the allowlist: never the signature, never an arbitrary header.
    let headers: Vec<&str> = event["headers"]
        .as_object()
        .expect("headers")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        headers,
        vec!["user-agent", "x-github-delivery", "x-github-event"]
    );
    Ok(())
}

#[tokio::test]
async fn a_failure_before_any_write_is_retried_until_attempts_run_out() -> Result<()> {
    let w = world().await?;
    w.space_hook("rf", "read-fail", json!({"limits": {"max_attempts": 2}}))
        .await;
    w.deliver_signed("rf", "d-1", json!({})).await;
    drain(&w.state).await;
    let d = &w.deliveries("rf").await[0];
    assert_eq!((d.status.as_str(), d.attempts), ("pending", 1));
    assert!(d.next_attempt_at.expect("due later") > chrono::Utc::now());
    // Not due yet: nothing to do.
    assert_eq!(drain(&w.state).await, 0);
    w.make_due().await;
    assert_eq!(drain(&w.state).await, 1);
    let d = &w.deliveries("rf").await[0];
    assert_eq!((d.status.as_str(), d.attempts), ("failed", 2));
    Ok(())
}

#[tokio::test]
async fn a_write_ends_the_retries_even_in_a_child_run() -> Result<()> {
    let w = world().await?;
    for (hook, script) in [("wf", "write-fail"), ("cwf", "child-write-fail")] {
        w.space_hook(hook, script, json!({})).await;
        w.deliver_signed(hook, "d-1", json!({})).await;
        drain(&w.state).await;
        let d = &w.deliveries(hook).await[0];
        assert_eq!((d.status.as_str(), d.attempts), ("failed", 1), "{hook}");
        assert!(
            d.error
                .as_deref()
                .is_some_and(|e| e.contains("not retried")),
            "{hook}: {:?}",
            d.error
        );
        let run = w.run(d.run_id.expect("a run")).await;
        assert!(run.first_write_at.is_some(), "{hook}");
    }
    Ok(())
}

/// T7 fails closed: when the first-write mark cannot be stored, the write is not sent — a retry
/// could otherwise repeat it, since the dispatcher would see no `first_write_at`.
#[tokio::test]
async fn a_write_whose_mark_fails_is_not_sent() -> Result<()> {
    let w = world().await?;
    w.db.conn
        .execute_unprepared(
            "CREATE FUNCTION refuse_mark() RETURNS trigger LANGUAGE plpgsql AS \
             $$ BEGIN RAISE EXCEPTION 'injected'; END $$; \
             CREATE TRIGGER refuse_mark BEFORE UPDATE OF first_write_at ON runs \
             FOR EACH ROW EXECUTE FUNCTION refuse_mark();",
        )
        .await?;
    for (hook, script) in [("wf", "write-fail"), ("cwf", "child-write-fail")] {
        w.space_hook(hook, script, json!({})).await;
        w.deliver_signed(hook, "d-1", json!({})).await;
        drain(&w.state).await;
        let d = &w.deliveries(hook).await[0];
        // Nothing was written, so the delivery may still be retried.
        assert_eq!((d.status.as_str(), d.attempts), ("pending", 1), "{hook}");
        let run = w.run(d.run_id.expect("a run")).await;
        assert!(run.first_write_at.is_none(), "{hook}");
    }
    assert!(
        !w.fixture.seen().iter().any(|r| r.method == "POST"),
        "a write reached the upstream"
    );
    Ok(())
}

#[tokio::test]
async fn a_restart_requeues_a_delivery_whose_run_never_wrote() -> Result<()> {
    let w = world().await?;
    let view = w.space_hook("gh", "echo", json!({})).await;
    assert_eq!(view["slug"], "gh");
    let hook = w
        .stores
        .hook()
        .get(&nested_support::slug("gh"))
        .await?
        .expect("hook");
    let deliveries = w.stores.delivery();
    for id in ["clean", "dirty"] {
        deliveries
            .insert(&NewDelivery {
                hook_id: hook.id,
                delivery_id: id.into(),
                event_type: None,
                headers: json!({}),
                body: Value::Null,
                body_sha256: None,
            })
            .await?;
    }
    // Both claimed as a dying server would have; the "dirty" one's run had written, and the
    // server died before linking it (`run_id` NULL): its `trigger_event_id` still finds it.
    let runs = w.stores.run();
    for _ in 0..2 {
        let d = deliveries
            .claim_next(chrono::Utc::now())
            .await?
            .expect("due");
        let run = runs
            .start(&NewRun {
                channel: RunChannel::Hook,
                trigger_event_id: Some(d.id),
                ..NewRun::for_tests(switchyard::model::Scope::Space, None, "a")
            })
            .await?;
        if d.delivery_id == "dirty" {
            runs.mark_write(&[run]).await?;
        } else {
            deliveries.set_run(d.id, run).await?;
        }
    }
    switchyard::server::runs_supervisor::interrupt_leftovers(&runs).await;
    triggers::recover(&w.stores).await;
    let status_of = |all: &[switchyard::store::DeliveryRecord], id: &str| {
        all.iter()
            .find(|d| d.delivery_id == id)
            .map(|d| d.status.clone())
            .expect("delivery")
    };
    let all = w.deliveries("gh").await;
    assert_eq!(status_of(&all, "clean"), "pending");
    assert_eq!(status_of(&all, "dirty"), "failed");
    assert_eq!(
        all.iter()
            .find(|d| d.delivery_id == "dirty")
            .map(|d| d.run_id),
        Some(None)
    );
    assert_eq!(drain(&w.state).await, 1);
    assert_eq!(status_of(&w.deliveries("gh").await, "clean"), "succeeded");
    Ok(())
}

#[tokio::test]
async fn a_space_hooks_runs_and_deliveries_are_its_reviewers_not_approvers() -> Result<()> {
    let w = world().await?;
    w.space_hook("gh", "echo", json!({})).await;
    w.deliver_signed("gh", "d-1", json!({})).await;
    let list = "/api/hooks/gh/deliveries";
    // Pending: no run yet, so nothing of one.
    let (_, pending) = w
        .json(Method::GET, list, None, Some(&w.admin_cookie), None)
        .await;
    assert_eq!(pending[0]["run_id"], Value::Null, "{pending:?}");
    assert_eq!(pending[0]["run_status"], Value::Null);
    assert_eq!(pending[0]["run_outcome"], Value::Null);
    drain(&w.state).await;
    let run_id = w.deliveries("gh").await[0].run_id.expect("run");
    let (_, reviewer) = w.cookie(&["member", "hook.gh.review"]).await?;
    let (_, approver) = w
        .cookie(&["member", "approver", "endpoint.a.review"])
        .await?;
    let path = format!("/api/runs/{run_id}");
    let (status, run) = w
        .json(Method::GET, &path, None, Some(&reviewer), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{run:?}");
    assert_eq!(run["channel"], "hook");
    let (status, _) = w
        .json(Method::GET, &path, None, Some(&approver), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, rows) = w.json(Method::GET, list, None, Some(&reviewer), None).await;
    assert_eq!(status, StatusCode::OK);
    // The delivery's row shows how its run came out, the single route too.
    assert_eq!(rows[0]["run_id"], json!(run_id));
    assert_eq!(
        (&rows[0]["run_status"], &rows[0]["run_outcome"]),
        (&json!("succeeded"), &json!("ok"))
    );
    let one = format!("{list}/{}", rows[0]["id"].as_str().expect("id"));
    let (status, row) = w.json(Method::GET, &one, None, Some(&reviewer), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (&row["run_status"], &row["run_outcome"]),
        (&json!("succeeded"), &json!("ok"))
    );
    let (status, _) = w.json(Method::GET, list, None, Some(&approver), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // The definition itself reads like any space object.
    let (status, _) = w
        .json(Method::GET, "/api/hooks/gh", None, Some(&approver), None)
        .await;
    assert_eq!(status, StatusCode::OK);

    // Redelivery is the admin's: a new production attempt.
    let d = &w.deliveries("gh").await[0];
    let redeliver = format!("/api/hooks/gh/deliveries/{}/redeliver", d.id);
    let (status, _) = w
        .json(Method::POST, &redeliver, None, Some(&reviewer), None)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = w
        .json(Method::POST, &redeliver, None, Some(&w.admin_cookie), None)
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(drain(&w.state).await, 1);
    let d = &w.deliveries("gh").await[0];
    assert_ne!(d.run_id, Some(run_id));
    assert_eq!(
        w.run(d.run_id.expect("run")).await.summary.status,
        RunState::Succeeded
    );
    Ok(())
}
