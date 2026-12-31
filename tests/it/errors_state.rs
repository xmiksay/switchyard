//! `GET /api/errors/state` and `/api/errors/count` (#67), the broken-state half: an endpoint
//! that fails to plan, a broken instance, an enabled trigger with `problems` and a runner that
//! is not connected or whose token expired — each listed to its owner, the space's to an
//! `admin`, never another user's, and gone the moment it is fixed. The events half:
//! `errors_events`.

use std::collections::BTreeSet;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use sea_orm::ConnectionTrait;
use serde_json::{Value, json};

use switchyard::model::{Scope, Slug};
use switchyard::store::{HookWrite, ScheduleWrite};

use crate::api_support::{self, Harness, admin, approve_all, setup};
use crate::expiring::runner;

pub(crate) async fn get(h: &Harness, cookie: &str, path: &str) -> Value {
    let (status, body) = api_support::with_cookie(h, cookie, Method::GET, path, None).await;
    assert_eq!(status, StatusCode::OK, "{path}: {body:?}");
    body
}

/// `kind:name` of every item of a page.
pub(crate) fn names(page: &Value) -> BTreeSet<String> {
    page["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|i| {
            let s = |k: &str| i[k].as_str().unwrap_or_default().to_owned();
            let name = if i["kind"] == "run" || i["kind"] == "firing" || i["kind"] == "delivery" {
                s("subject")
            } else {
                s("name")
            };
            format!("{}:{name}", s("kind"))
        })
        .collect()
}

pub(crate) fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

/// The state list and the badge count agree, and the list is what `expected` names.
async fn state_is(h: &Harness, cookie: &str, expected: &[&str]) -> Value {
    let page = get(h, cookie, "/api/errors/state").await;
    assert_eq!(names(&page), set(expected), "{page:#}");
    assert_eq!(page["total"], json!(expected.len()));
    let count = get(h, cookie, "/api/errors/count").await;
    assert_eq!(count["state"], page["total"], "{count:?}");
    page
}

async fn ok(h: &Harness, cookie: &str, method: Method, path: &str, body: Value) {
    let (status, out) = api_support::with_cookie(h, cookie, method, path, Some(body)).await;
    assert!(status.is_success(), "{path}: {status} {out:?}");
}

fn script(slug: &str) -> Value {
    json!({"slug": slug, "output_schema": {}, "source": "1", "instances": [], "access": "read"})
}

/// What m0018 did to a script (`write`), behind every check's back; the generation moves as
/// any write's would.
async fn make_write(h: &Harness, slug: &str) -> Result<()> {
    h.db.conn
        .execute_unprepared(&format!(
            "UPDATE scripts SET access = 'write' WHERE slug = '{slug}'"
        ))
        .await?;
    h.stores.meta().bump_definitions_generation().await?;
    Ok(())
}

async fn space_service(h: &Harness, slug: &str) {
    let body = json!({
        "slug": slug, "scope": "space",
        "base_url": format!("https://{slug}.example.com/"),
        "origin_allowlist": [format!("https://{slug}.example.com")],
        "timeout_ms": 5000, "max_concurrency": 4, "max_response_bytes": 1_000_000
    });
    let (status, resp) = admin(h, Method::POST, "/api/services", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{resp:?}");
    approve_all(h).await;
}

#[tokio::test]
async fn broken_state_is_listed_to_its_owner_and_gone_once_fixed() -> Result<()> {
    let h = setup().await?;
    let (alice, a) = h.cookie_for(&["member"]).await?;
    let (bob, b) = h.cookie_for(&["member", "editor", "approver"]).await?;
    let admin_cookie = h.admin_cookie.clone();

    // Alice's read endpoint over a script that turns `write`: it stops planning.
    ok(&h, &a, Method::POST, "/api/scripts", script("a-script")).await;
    let endpoint = json!({"slug": "a-ep", "items": [{"script": "a-script"}]});
    ok(&h, &a, Method::POST, "/api/endpoints", endpoint).await;
    // Bob's the same, so nobody but Bob sees it.
    ok(&h, &b, Method::POST, "/api/scripts", script("b-script")).await;
    let endpoint = json!({"slug": "b-ep", "items": [{"script": "b-script"}]});
    ok(&h, &b, Method::POST, "/api/endpoints", endpoint).await;
    state_is(&h, &a, &[]).await;
    make_write(&h, "a-script").await?;
    make_write(&h, "b-script").await?;

    // Alice's instance over a space service the admin deletes.
    space_service(&h, "svc-gone").await;
    let inst = json!({"slug": "a-inst", "service": "svc-gone"});
    ok(&h, &a, Method::POST, "/api/instances", inst).await;
    let (status, resp) = admin(&h, Method::DELETE, "/api/services/svc-gone", None).await;
    assert!(status.is_success(), "{resp:?}");
    approve_all(&h).await;

    // Runners: never connected, each in its scope; a revoked one is no error.
    runner(&h, "space-runner", Scope::Space, 30).await?;
    let a_runner = runner(&h, "a-runner", Scope::User(alice), 30).await?;
    runner(&h, "b-runner", Scope::User(bob), 30).await?;
    let gone = runner(&h, "a-revoked", Scope::User(alice), 30).await?;
    h.stores.runner().revoke(gone).await?;

    // Space triggers whose approval stored problems.
    let hook = h
        .stores
        .hook()
        .create(
            &"broken-hook".parse::<Slug>()?,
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
    h.stores
        .hook()
        .set_problems(hook.id, &["script \"x\" was deleted".to_owned()])
        .await?;
    let schedule = h
        .stores
        .schedule()
        .create(
            &"broken-schedule".parse::<Slug>()?,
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
    h.stores
        .schedule()
        .set_problems(schedule.id, &["takes args".to_owned()])
        .await?;

    // Disabled, the triggers' problems refuse nothing yet.
    state_is(&h, &admin_cookie, &["runner:space-runner"]).await;
    h.db.conn
        .execute_unprepared(&format!(
            "UPDATE hooks SET secret = '\"x\"', enabled = true WHERE id = '{}'; \
             UPDATE schedules SET enabled = true, next_run_at = now() + interval '1 day' \
             WHERE id = '{}'",
            hook.id, schedule.id
        ))
        .await?;

    // Above its read ceiling, an endpoint both fails to plan and breaks a pack rule.
    let page = state_is(
        &h,
        &a,
        &[
            "endpoint:a-ep",
            "endpoint:a-ep",
            "instance:a-inst",
            "runner:a-runner",
        ],
    )
    .await;
    let ep = page["items"]
        .as_array()
        .and_then(|items| items.iter().find(|i| i["code"] == "plan_failed"))
        .cloned()
        .unwrap_or_default();
    assert_eq!(ep["code"], "plan_failed", "{ep:?}");
    assert_eq!(ep["scope"], "personal");
    assert_eq!(ep["owner_id"], json!(alice));
    assert_eq!(ep["key"], "a-ep");
    assert!(
        ep["message"]
            .as_str()
            .is_some_and(|m| m.contains("ceiling")),
        "{ep:?}"
    );
    state_is(
        &h,
        &b,
        &["endpoint:b-ep", "endpoint:b-ep", "runner:b-runner"],
    )
    .await;
    // The admin: the space's and its own — never Alice's or Bob's.
    let page = state_is(
        &h,
        &admin_cookie,
        &[
            "hook:broken-hook",
            "runner:space-runner",
            "schedule:broken-schedule",
        ],
    )
    .await;
    let hook_item = &page["items"][0];
    assert_eq!(hook_item["code"], "trigger_problems");
    assert_eq!(hook_item["message"], "script \"x\" was deleted");

    let page = get(&h, &a, "/api/errors/state?kind=runner").await;
    assert_eq!(page["items"][0]["code"], "offline", "{page:?}");
    assert_eq!(page["items"][0]["message"], "has never connected");
    assert!(page["items"][0]["since"].is_string());

    // Fixing each one removes it.
    let mut fixed = script("a-script");
    fixed["access"] = json!("read");
    ok(&h, &a, Method::PUT, "/api/scripts/a-script", fixed).await;
    let (status, resp) =
        api_support::with_cookie(&h, &a, Method::DELETE, "/api/instances/a-inst", None).await;
    assert!(status.is_success(), "{resp:?}");
    h.stores.runner().revoke(a_runner).await?;
    state_is(&h, &a, &[]).await;
    h.stores.hook().set_problems(hook.id, &[]).await?;
    h.stores.schedule().set_problems(schedule.id, &[]).await?;
    state_is(&h, &admin_cookie, &["runner:space-runner"]).await;
    h.db.teardown().await
}

#[tokio::test]
async fn the_state_list_filters_sorts_pages_and_tags() -> Result<()> {
    let h = setup().await?;
    let admin_cookie = h.admin_cookie.clone();
    for name in ["r-b", "r-a", "r-c"] {
        runner(&h, name, Scope::Space, 30).await?;
    }
    let personal = runner(&h, "r-mine", h.admin_scope(), 30).await?;
    let (status, body) = admin(&h, Method::POST, "/api/tags", Some(json!({"slug": "ops"}))).await;
    assert_eq!(status, StatusCode::CREATED, "{body:?}");
    let path = format!("/api/object_tags/runner/{personal}");
    ok(
        &h,
        &admin_cookie,
        Method::PUT,
        &path,
        json!({"tags": ["ops"]}),
    )
    .await;

    let page = get(
        &h,
        &admin_cookie,
        "/api/errors/state?sort=name&limit=2&offset=1",
    )
    .await;
    let names_of = |p: &Value| -> Vec<String> {
        p["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|i| i["name"].as_str().map(str::to_owned))
            .collect()
    };
    assert_eq!(names_of(&page), ["r-b", "r-c"]);
    assert_eq!(
        (page["total"].clone(), page["limit"].clone()),
        (json!(4), json!(2))
    );
    let page = get(
        &h,
        &admin_cookie,
        "/api/errors/state?sort=name&order=desc&limit=1",
    )
    .await;
    assert_eq!(names_of(&page), ["r-mine"]);
    let page = get(&h, &admin_cookie, "/api/errors/state?scope=personal").await;
    assert_eq!(names_of(&page), ["r-mine"]);
    assert_eq!(page["items"][0]["tags"], json!(["ops"]));
    assert_eq!(page["items"][0]["code"], "offline");
    let page = get(&h, &admin_cookie, "/api/errors/state?tag=ops").await;
    assert_eq!(names_of(&page), ["r-mine"]);
    let page = get(&h, &admin_cookie, "/api/errors/state?q=R-A").await;
    assert_eq!(names_of(&page), ["r-a"]);
    let page = get(&h, &admin_cookie, "/api/errors/state?code=plan_failed").await;
    assert_eq!(page["total"], 0);
    for bad in ["kind=nope", "sort=at", "status=failed"] {
        let (status, _) = api_support::with_cookie(
            &h,
            &admin_cookie,
            Method::GET,
            &format!("/api/errors/state?{bad}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    }
    h.db.teardown().await
}

/// A runner whose token expired is `token_expired`, pointing to the expiry report, not
/// "not connected" forever.
#[tokio::test]
async fn a_runner_with_an_expired_token_says_so() -> Result<()> {
    let h = setup().await?;
    let id = runner(&h, "r-expired", Scope::Space, 30).await?;
    runner(&h, "r-live", Scope::Space, 30).await?;
    h.db.conn
        .execute_unprepared(&format!(
            "UPDATE runners SET token_expires_at = now() - interval '1 hour', \
             last_seen_at = now() - interval '2 hours' WHERE id = '{id}'"
        ))
        .await?;
    let page = state_is(&h, &h.admin_cookie, &["runner:r-expired", "runner:r-live"]).await;
    let items = page["items"].as_array().cloned().unwrap_or_default();
    let by_name = |n: &str| {
        items
            .iter()
            .find(|i| i["name"] == n)
            .cloned()
            .unwrap_or_default()
    };
    let expired = by_name("r-expired");
    assert_eq!(expired["code"], "token_expired", "{expired:?}");
    assert!(
        expired["message"]
            .as_str()
            .is_some_and(|m| m.contains("Expiring")),
        "{expired:?}"
    );
    assert_eq!(by_name("r-live")["code"], "offline");
    let page = get(&h, &h.admin_cookie, "/api/errors/state?code=token_expired").await;
    assert_eq!(names(&page), set(&["runner:r-expired"]));
    h.db.teardown().await
}
