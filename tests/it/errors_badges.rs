//! `GET /api/errors/count`'s per-kind badges and the events list's `target` facet (#67 round 3):
//! a run counts on its target (a method or a nested endpoint's tool on `endpoint`, a script —
//! however started — on its script), a firing on its schedule, a delivery on its hook; test and
//! draft runs, and the runs under them, are no errors at all. And the broken state is re-planned
//! only when live definitions change: saving a space draft moves nothing, approving it does.

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};
use uuid::Uuid;

use switchyard::model::Scope;
use switchyard::store::{NewRun, RunChannel, RunFinish, RunOutcome, RunState, RunTargetKind};

use crate::api_support::{self, Harness, admin, approve_all, setup};
use crate::errors_events::triggers;
use crate::errors_state::{get, names, set};
use crate::expiring::runner;

/// A failed space run of `target` (`kind`), shaped by `tweak`.
async fn failed(
    h: &Harness,
    kind: RunTargetKind,
    target: &str,
    tweak: impl FnOnce(&mut NewRun),
) -> Result<Uuid> {
    let mut new = NewRun::for_tests(Scope::Space, Some(h.admin_id), "ep");
    new.target_kind = kind;
    new.target_slug = target.parse()?;
    tweak(&mut new);
    let finish = RunFinish {
        status: RunState::Failed,
        outcome: Some(RunOutcome::Error),
        ..RunFinish::for_tests(RunOutcome::Ok)
    };
    Ok(h.stores.run().create(&new, &finish, &[]).await?)
}

async fn count(h: &Harness) -> Value {
    get(h, &h.admin_cookie, "/api/errors/count").await
}

#[tokio::test]
async fn test_and_draft_runs_are_neither_listed_nor_counted() -> Result<()> {
    let h = setup().await?;
    failed(&h, RunTargetKind::ApiCall, "real", |_| {}).await?;
    let test = failed(&h, RunTargetKind::Script, "tried", |r| {
        r.channel = RunChannel::Test;
    })
    .await?;
    failed(&h, RunTargetKind::Endpoint, "tried-child", |r| {
        r.channel = RunChannel::Nested;
        r.parent_run_id = Some(test);
    })
    .await?;
    let draft = failed(&h, RunTargetKind::Script, "drafted", |r| {
        r.channel = RunChannel::Hook;
        r.endpoint_slug = None;
        r.draft = true;
    })
    .await?;
    failed(&h, RunTargetKind::Agent, "drafted-agent", |r| {
        r.channel = RunChannel::Script;
        r.parent_run_id = Some(draft);
    })
    .await?;

    let page = get(&h, &h.admin_cookie, "/api/errors/events").await;
    assert_eq!(names(&page), set(&["run:real"]), "{page:#}");
    assert_eq!(page["total"], 1);
    let counts = count(&h).await;
    assert_eq!(counts["events"], 1, "{counts:#}");
    assert_eq!(counts["kinds"]["endpoint"]["events"], 1);
    for kind in ["script", "agent"] {
        assert_eq!(counts["kinds"][kind]["events"], 0, "{kind}: {counts:#}");
    }
    let page = get(&h, &h.admin_cookie, "/api/errors/events?target=script").await;
    assert_eq!(page["total"], 0, "{page:#}");
    h.db.teardown().await
}

#[tokio::test]
async fn badges_count_per_kind_and_the_target_facet_narrows_the_list() -> Result<()> {
    let h = setup().await?;
    failed(&h, RunTargetKind::ApiCall, "via-method", |_| {}).await?;
    failed(&h, RunTargetKind::Endpoint, "nested-ep", |_| {}).await?;
    failed(&h, RunTargetKind::Script, "a-script", |_| {}).await?;
    // A hook's run of the same script counts on the script, beside the hook's own delivery.
    failed(&h, RunTargetKind::Script, "a-script", |r| {
        r.channel = RunChannel::Hook;
        r.endpoint_slug = None;
    })
    .await?;
    failed(&h, RunTargetKind::Command, "a-cmd", |_| {}).await?;
    failed(&h, RunTargetKind::Agent, "an-agent", |_| {}).await?;
    triggers(&h).await?;
    runner(&h, "r-off", Scope::Space, 30).await?;

    let counts = count(&h).await;
    let kinds = counts["kinds"].as_object().cloned().unwrap_or_default();
    let listed: Vec<&str> = kinds.keys().map(String::as_str).collect();
    assert_eq!(
        listed,
        [
            "agent", "api_call", "command", "endpoint", "hook", "instance", "runner", "schedule",
            "script", "service", "skill"
        ],
        "every kind, zeros included"
    );
    for (kind, state, events) in [
        ("endpoint", 0, 2),
        ("script", 0, 2),
        ("command", 0, 1),
        ("agent", 0, 1),
        ("hook", 0, 1),
        ("schedule", 0, 1),
        ("runner", 1, 0),
        ("instance", 0, 0),
    ] {
        assert_eq!(
            counts["kinds"][kind],
            json!({"state": state, "events": events}),
            "{kind}"
        );
    }
    let events = get(&h, &h.admin_cookie, "/api/errors/events").await;
    let state = get(&h, &h.admin_cookie, "/api/errors/state").await;
    assert_eq!(
        (counts["events"].clone(), counts["state"].clone()),
        (events["total"].clone(), state["total"].clone()),
        "the totals are the lists' totals"
    );
    assert_eq!(counts["events"], 8);

    for (query, expected) in [
        ("target=endpoint", &["run:via-method", "run:nested-ep"][..]),
        ("target=script", &["run:a-script"]),
        ("target=hook", &["delivery:the-hook"]),
        (
            "target=schedule&target=agent",
            &["firing:the-schedule", "run:an-agent"],
        ),
        ("target=runner", &[]),
        ("target=hook&kind=run", &[]),
    ] {
        let page = get(&h, &h.admin_cookie, &format!("/api/errors/events?{query}")).await;
        assert_eq!(names(&page), set(expected), "{query}: {page:#}");
    }
    let page = get(&h, &h.admin_cookie, "/api/errors/events?target=script").await;
    assert_eq!(page["total"], 2, "both of the script's runs");
    // `api_call` is a badge kind of its own (#88: a definition breaking a pack rule), but a
    // method's run counts on its endpoint, so no event matches it.
    let page = get(&h, &h.admin_cookie, "/api/errors/events?target=api_call").await;
    assert_eq!(page["total"], 0, "{page:#}");
    let (status, _) = api_support::with_cookie(
        &h,
        &h.admin_cookie,
        Method::GET,
        "/api/errors/events?target=api_calls",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    h.db.teardown().await
}

/// The broken state follows the live definitions: a pending space draft that would break a
/// user's instance leaves the counter and the list alone until it is approved.
#[tokio::test]
async fn saving_a_draft_replans_nothing_approving_does() -> Result<()> {
    let h = setup().await?;
    let (_, alice) = h.cookie_for(&["member"]).await?;
    let service = json!({
        "slug": "svc", "scope": "space",
        "base_url": "https://svc.example.com/",
        "origin_allowlist": ["https://svc.example.com"],
        "timeout_ms": 5000, "max_concurrency": 4, "max_response_bytes": 1_000_000
    });
    let (status, body) = admin(&h, Method::POST, "/api/services", Some(service)).await;
    assert_eq!(status, StatusCode::CREATED, "{body:?}");
    approve_all(&h).await;
    let inst = json!({"slug": "a-inst", "service": "svc"});
    let (status, body) =
        api_support::with_cookie(&h, &alice, Method::POST, "/api/instances", Some(inst)).await;
    assert!(status.is_success(), "{body:?}");

    assert_eq!(names(&get(&h, &alice, "/api/errors/state").await), set(&[]));
    let generation = h.stores.meta().definitions_generation().await?;

    let (status, body) = admin(&h, Method::DELETE, "/api/services/svc", None).await;
    assert!(status.is_success(), "{body:?}");
    assert_eq!(
        h.stores.meta().definitions_generation().await?,
        generation,
        "a pending draft is no live change"
    );
    assert_eq!(
        names(&get(&h, &alice, "/api/errors/state").await),
        set(&[]),
        "the cached state holds"
    );

    approve_all(&h).await;
    assert!(h.stores.meta().definitions_generation().await? > generation);
    assert_eq!(
        names(&get(&h, &alice, "/api/errors/state").await),
        set(&["instance:a-inst"])
    );
    h.db.teardown().await
}
