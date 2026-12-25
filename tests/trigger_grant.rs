//! The trigger grant (identity §4, roadmap Fáze 3): its own OIDC round (`prompt=none`), listed
//! as `kind=trigger`, one per user; a personal schedule reaching its owner's delegated instance
//! saves only with it, and its run delegates as the owner through it — until it is revoked.

mod common;
mod fixture;

#[path = "oidc_support/flow.rs"]
mod flow;
#[path = "oidc_support/idp.rs"]
mod idp;
#[path = "oidc_support/idp_grants.rs"]
mod idp_grants;
#[path = "oauth_support/wire.rs"]
mod wire;

mod delegation_support;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::json;

use delegation_support::{D, call, created, setup};
use flow::login_as;

/// `POST /api/grants/trigger/start` as the SPA's fetch sends it, with `content_type`.
async fn start(
    d: &D,
    cookie: &str,
    content_type: &str,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let req = axum::http::Request::builder()
        .method("POST")
        .uri("/api/grants/trigger/start")
        .header(axum::http::header::COOKIE, cookie)
        .header(axum::http::header::CONTENT_TYPE, content_type)
        .body(axum::body::Body::from("{}"))
        .expect("valid request");
    wire::send(&d.router, req).await
}

/// Runs the trigger grant round for `cookie`; where the browser ends up.
async fn grant_round(d: &D, cookie: &str) -> String {
    let (status, headers, body) = start(d, cookie, "application/json").await;
    assert_eq!(status, StatusCode::OK);
    let started: serde_json::Value = serde_json::from_slice(&body).expect("json");
    let mut next = started["url"]
        .as_str()
        .expect("an authorize url")
        .to_owned();
    let mut flow = flow::set_cookie_value(&headers, flow::FLOW_COOKIE);
    while next.starts_with(&d.idp.base_url) {
        let response = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("client")
            .get(&next)
            .send()
            .await
            .expect("idp reachable");
        let back = response.headers()[reqwest::header::LOCATION]
            .to_str()
            .expect("location")
            .to_owned();
        let path = back
            .split_once("/login/oidc/callback")
            .map(|(_, rest)| format!("/login/oidc/callback{rest}"))
            .expect("back to the callback");
        let cookies = format!(
            "{cookie}; {}={}",
            flow::FLOW_COOKIE,
            flow.clone().unwrap_or_default()
        );
        let (_, headers, _) = wire::get(&d.router, &path, Some(&cookies)).await;
        next = wire::location(&headers);
        flow = flow::set_cookie_value(&headers, flow::FLOW_COOKIE).or(flow);
    }
    next
}

/// A cross-site page can navigate (GET) or post a form with the visitor's Lax cookie; neither
/// starts the round, so neither can hand them a grant.
#[tokio::test]
async fn a_forgeable_request_does_not_start_the_trigger_grant_round() -> Result<()> {
    let Some(d) = setup().await? else {
        return Ok(());
    };
    let alice = login_as(&d.router, &d.idp, "alice", &["member", "admin"])
        .await
        .expect("login");
    let (status, headers, _) =
        wire::get(&d.router, "/api/grants/trigger/start", Some(&alice)).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    assert!(headers.get(axum::http::header::SET_COOKIE).is_none());
    for simple in ["application/x-www-form-urlencoded", "text/plain"] {
        let (status, headers, _) = start(&d, &alice, simple).await;
        assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "{simple}");
        assert!(headers.get(axum::http::header::SET_COOKIE).is_none());
    }
    let (_, grants) = call(
        &d.router,
        &alice,
        Method::GET,
        "/api/grants?kind=trigger",
        None,
    )
    .await;
    assert_eq!(grants.as_array().map(Vec::len), Some(0), "{grants:?}");
    Ok(())
}

#[tokio::test]
async fn a_personal_schedule_delegates_through_its_owners_trigger_grant() -> Result<()> {
    let Some(d) = setup().await? else {
        return Ok(());
    };
    let alice = login_as(&d.router, &d.idp, "alice", &["member", "admin"])
        .await
        .expect("login");
    d.space_service(&alice).await;
    created(
        &d.router,
        &alice,
        "/api/authorizations",
        json!({"slug": "my-obo", "kind": "delegated", "flow": "obo"}),
    )
    .await;
    created(
        &d.router,
        &alice,
        "/api/instances",
        json!({"slug": "my-crm", "service": "crm", "authorization": "my-obo",
               "scopes": ["api://crm/.default"]}),
    )
    .await;
    created(
        &d.router,
        &alice,
        "/api/scripts",
        json!({"slug": "who", "source": "api(\"my-crm\", \"whoami\", #{}).await?",
               "instances": ["my-crm"]}),
    )
    .await;
    let schedule = json!({"slug": "nightly", "script": "who", "cron": "0 3 * * *",
                          "enabled": true});
    let (status, body) = call(
        &d.router,
        &alice,
        Method::POST,
        "/api/schedules",
        Some(schedule.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body:?}");

    let landed = grant_round(&d, &alice).await;
    assert_eq!(landed, "/mcp-clients?trigger_grant=granted");
    let last = d.idp.authorize_queries();
    assert_eq!(
        last.last()
            .and_then(|q| q.get("prompt"))
            .map(String::as_str),
        Some("none")
    );
    // A second round replaces the grant: one per user.
    grant_round(&d, &alice).await;
    let (status, grants) = call(
        &d.router,
        &alice,
        Method::GET,
        "/api/grants?kind=trigger",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(grants.as_array().map(Vec::len), Some(1), "{grants:?}");

    let (status, body) = call(
        &d.router,
        &alice,
        Method::POST,
        "/api/schedules",
        Some(schedule),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body:?}");
    let before = d.fixture.seen().len();
    let (status, fired) = call(
        &d.router,
        &alice,
        Method::POST,
        "/api/schedules/nightly/run",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{fired:?}");
    let run_id: uuid::Uuid = serde_json::from_value(fired["run_id"].clone())?;
    let mut handle_done = false;
    for _ in 0..50 {
        let (_, run) = call(
            &d.router,
            &alice,
            Method::GET,
            &format!("/api/runs/{run_id}"),
            None,
        )
        .await;
        if run["status"] != "running" {
            assert_eq!(run["status"], "succeeded", "{run:?}");
            handle_done = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(handle_done, "the run did not end");
    let header = d
        .fixture
        .seen()
        .get(before)
        .and_then(|r| r.headers.get("authorization").cloned())
        .expect("a credential");
    assert!(header.starts_with("Bearer dt|obo|alice|"), "{header}");
    let detail = d
        .state
        .stores()
        .run()
        .get(&switchyard::store::RunVisibility::All, run_id)
        .await?
        .expect("run")
        .0;
    assert_eq!(detail.delegation.as_deref(), Some("trigger"));

    // Revoked, the next fire is refused before anything is minted.
    let id = grants[0]["id"].as_str().expect("id").to_owned();
    let (status, _) = call(
        &d.router,
        &alice,
        Method::DELETE,
        &format!("/api/grants/{id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, refused) = call(
        &d.router,
        &alice,
        Method::POST,
        "/api/schedules/nightly/run",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused:?}");
    assert_eq!(d.fixture.seen().len(), before + 1);
    let (_, shown) = call(
        &d.router,
        &alice,
        Method::GET,
        "/api/schedules/nightly",
        None,
    )
    .await;
    assert_eq!(shown["broken"], true, "{shown:?}");

    // Granted again, the next fire runs without re-saving the schedule, and it reads clean.
    grant_round(&d, &alice).await;
    let (status, fired) = call(
        &d.router,
        &alice,
        Method::POST,
        "/api/schedules/nightly/run",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{fired:?}");
    let (_, shown) = call(
        &d.router,
        &alice,
        Method::GET,
        "/api/schedules/nightly",
        None,
    )
    .await;
    assert_eq!(shown["broken"], false, "{shown:?}");
    assert_eq!(shown["problems"], json!([]), "{shown:?}");
    Ok(())
}
