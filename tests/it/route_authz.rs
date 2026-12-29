//! The whole route table walked as callers that must get nothing (Fáze H): an anonymous request,
//! a service token on the session-only `/api`, and a member reaching another member's personal
//! objects. The table (`route_table`) is checked against the routes `src/server` declares, so a
//! new route without a row fails here first.
//!
//! The parity check compares `(method, path)` pairs, and the built router must answer `405` to
//! every method a path's rows do not list, so a method added to an existing path fails too.
//! Limit, by design: the foreign walk sends no body, so it covers `GET`, `DELETE` and the body-less `POST` actions.

use crate::api_support;
use crate::route_table::{ROUTES, Route};

use std::collections::BTreeSet;

use anyhow::{Context, Result};
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use serde_json::json;
use tower::ServiceExt;

use api_support::{Harness, as_cookie, setup};
use switchyard::model::{Scope, Slug};

/// The argument list of every `.route(…)` call in `src`, parentheses balanced.
fn route_calls(src: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = src;
    while let Some(at) = rest.find(".route(") {
        let args = &rest[at + ".route(".len()..];
        let mut depth = 1;
        let end = args
            .char_indices()
            .find(|&(_, c)| {
                match c {
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    _ => {}
                }
                depth == 0
            })
            .map_or(args.len(), |(i, _)| i);
        out.push(&args[..end]);
        rest = &args[end..];
    }
    out
}

/// Every `(method, path)` that a `.route("…", get(..).post(..))` under `src/server` declares,
/// `/api`-prefixed where `server::api` nests it; `any(..)` is `ANY`.
fn declared() -> Result<BTreeSet<(String, String)>> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/server");
    let path_re = regex::Regex::new(r#"^\s*"([^"]+)""#)?;
    let method_re = regex::Regex::new(r"\b(get|post|put|patch|delete|any)\(")?;
    let mut out = BTreeSet::new();
    let mut dirs = vec![root.clone()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).with_context(|| format!("{}", dir.display()))? {
            let path = entry?.path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let api = path.starts_with(root.join("api"));
            let text = std::fs::read_to_string(&path)?;
            for call in route_calls(&text) {
                // `.route(` of something that is not a router (`Hub::route`) has no literal path.
                let Some(c) = path_re.captures(call) else {
                    continue;
                };
                let p = if api {
                    format!("/api{}", &c[1])
                } else {
                    c[1].to_owned()
                };
                let methods: Vec<_> = method_re
                    .captures_iter(&call[c[0].len()..])
                    .map(|m| m[1].to_uppercase())
                    .collect();
                anyhow::ensure!(!methods.is_empty(), "{p}: no method found");
                for m in methods {
                    out.insert((m, p.clone()));
                }
            }
        }
    }
    Ok(out)
}

#[test]
fn the_table_lists_every_declared_route() -> Result<()> {
    let table: BTreeSet<(String, String)> = ROUTES
        .iter()
        .map(|r| (r.method.to_owned(), r.path.to_owned()))
        .collect();
    let declared = declared()?;
    let missing: Vec<_> = declared.difference(&table).collect();
    let stale: Vec<_> = table.difference(&declared).collect();
    assert!(missing.is_empty(), "routes without a row: {missing:?}");
    assert!(stale.is_empty(), "rows without a route: {stale:?}");
    Ok(())
}

/// The same on the built router, whatever the code looks like: every method a path's rows do not
/// list answers `405`. A path answering `ANY` is left out, and so is `/api/v1`, whose routes
/// answer every other method with its uniform `not_found` (`api::v1::router`).
#[tokio::test]
async fn no_path_answers_a_method_without_a_row() -> Result<()> {
    let h = setup().await?;
    let mut listed: std::collections::BTreeMap<&str, BTreeSet<&str>> = Default::default();
    for r in ROUTES {
        listed.entry(r.path).or_default().insert(r.method);
    }
    let mut checked = 0;
    for (path, methods) in listed
        .iter()
        .filter(|(p, m)| !m.contains("ANY") && !p.starts_with("/api/v1/"))
    {
        let uri = concrete(path);
        for m in ["GET", "POST", "PUT", "PATCH", "DELETE"] {
            if methods.contains(m) {
                continue;
            }
            let (status, _) = send(&h, m.parse()?, &uri, None).await?;
            assert_eq!(
                status,
                StatusCode::METHOD_NOT_ALLOWED,
                "{m} {path}: a method without a row in route_table"
            );
            checked += 1;
        }
    }
    assert!(checked > 100, "checked only {checked} methods");
    h.db.teardown().await
}

/// `path` with every `{param}` filled in: ids as a fresh uuid, the rest as `x`.
fn concrete(path: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    path.split('/')
        .map(|seg| match seg {
            "{id}" | "{version_id}" => id.clone(),
            "{*rest}" | "{*path}" => "x/y".to_owned(),
            s if s.starts_with('{') => "x".to_owned(),
            s => s.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn method(r: &Route) -> Method {
    match r.method {
        "ANY" => Method::GET,
        m => m.parse().unwrap_or(Method::GET),
    }
}

fn bearer_only(path: &str) -> bool {
    path == "/mcp" || path.starts_with("/mcp/") || path.starts_with("/api/v1")
}

async fn send(
    h: &Harness,
    method: Method,
    path: &str,
    auth: Option<(&str, &str)>,
) -> Result<(StatusCode, bool)> {
    let mut req = Request::builder().method(method).uri(path);
    if let Some((name, value)) = auth {
        req = req.header(name, value);
    }
    let resp = h.router.clone().oneshot(req.body(Body::empty())?).await?;
    Ok((
        resp.status(),
        resp.headers().contains_key(header::WWW_AUTHENTICATE),
    ))
}

#[tokio::test]
async fn no_route_takes_an_anonymous_caller() -> Result<()> {
    let h = setup().await?;
    for r in ROUTES.iter().filter(|r| r.public.is_none()) {
        let path = concrete(r.path);
        let (status, challenge) = send(&h, method(r), &path, None).await?;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{} {path}", r.method);
        if bearer_only(r.path) {
            assert!(challenge, "{} {path}: no WWW-Authenticate", r.method);
        }
    }
    h.db.teardown().await
}

#[tokio::test]
async fn no_session_route_takes_a_service_token() -> Result<()> {
    let h = setup().await?;
    let bearer = format!("Bearer {}", h.mcp_token);
    for r in ROUTES
        .iter()
        .filter(|r| r.public.is_none() && r.path.starts_with("/api") && !bearer_only(r.path))
    {
        let path = concrete(r.path);
        let (status, _) = send(&h, method(r), &path, Some(("authorization", &bearer))).await?;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{} {path}", r.method);
    }
    h.db.teardown().await
}

/// A's personal objects, by the route prefix that addresses them.
pub(crate) struct Mine {
    pub(crate) owner: uuid::Uuid,
    pub(crate) cookie: String,
    pub(crate) ids: Vec<(&'static str, String)>,
}

async fn created(h: &Harness, cookie: &str, path: &str, body: serde_json::Value) -> Result<()> {
    let (status, resp) = as_cookie(h, cookie, Method::POST, path, Some(body)).await;
    anyhow::ensure!(status == StatusCode::CREATED, "{path}: {status} {resp:?}");
    Ok(())
}

pub(crate) async fn alices(h: &Harness) -> Result<Mine> {
    let (owner, cookie) = h.cookie_for(&["member", "editor"]).await?;
    let base = "http://127.0.0.1:9";
    created(
        h,
        &cookie,
        "/api/services",
        json!({"slug": "a-svc", "base_url": base,
        "origin_allowlist": [base], "timeout_ms": 5000, "max_concurrency": 4,
        "max_response_bytes": 100000}),
    )
    .await?;
    created(
        h,
        &cookie,
        "/api/api_calls",
        json!({"slug": "a-call", "service": "a-svc",
        "method": "GET", "path_template": "/x", "access": "read"}),
    )
    .await?;
    created(
        h,
        &cookie,
        "/api/scripts",
        json!({"slug": "a-script", "output_schema": {}, "source": "1", "access": "read"}),
    )
    .await?;
    created(
        h,
        &cookie,
        "/api/endpoints",
        json!({"slug": "a-ep", "items": [{"script": "a-script"}]}),
    )
    .await?;
    created(
        h,
        &cookie,
        "/api/instances",
        json!({"slug": "a-inst", "service": "a-svc"}),
    )
    .await?;
    created(
        h,
        &cookie,
        "/api/authorizations",
        json!({"slug": "a-auth", "kind": "token",
        "credential": "t"}),
    )
    .await?;
    let scope = Scope::User(owner);
    let slug = |s: &str| -> Result<Slug> { s.parse().context("slug") };
    let mut cmd = crate::command_support::command("a-cmd", &["true"], Vec::new());
    cmd.scope = scope;
    h.stores.command().create(&cmd).await.context("command")?;
    let skill = switchyard::agent::SkillDef {
        scope,
        slug: slug("a-skill")?,
        spec: crate::agent_support::skill(),
    };
    h.stores.skill().put(&skill, true).await.context("skill")?;
    let mut spec = crate::agent_support::reviewer();
    spec.endpoints.clear();
    spec.skills.clear();
    spec.allowed_tools = vec!["Read".into()];
    let agent = switchyard::agent::AgentDef {
        scope,
        slug: slug("a-agent")?,
        spec,
    };
    h.stores.agent().put(&agent, true).await.context("agent")?;
    let (runner, _) = h
        .stores
        .runner()
        .create(
            "a-runner",
            scope,
            &BTreeSet::new(),
            Some(owner),
            std::time::Duration::from_secs(60),
        )
        .await?;
    h.stores
        .var()
        .set(
            scope,
            "A_VAR",
            &switchyard::secret::Secret::for_tests("v"),
            Some(owner),
        )
        .await?;
    let token = h
        .stores
        .service_token()
        .mint(owner, "a".into(), None, BTreeSet::new(), false)
        .await?;
    let (status, ran) = as_cookie(
        h,
        &cookie,
        Method::POST,
        "/api/scripts/a-script/test",
        Some(json!({"args": {}, "endpoint": "a-ep"})),
    )
    .await;
    anyhow::ensure!(status == StatusCode::OK, "test run: {status} {ran:?}");
    let run = ran["run_id"].as_str().context("run_id")?.to_owned();
    Ok(Mine {
        owner,
        cookie,
        ids: vec![
            ("/api/services/", "a-svc".into()),
            ("/api/api_calls/", "a-call".into()),
            ("/api/scripts/", "a-script".into()),
            ("/api/endpoints/", "a-ep".into()),
            ("/api/instances/", "a-inst".into()),
            ("/api/authorizations/", "a-auth".into()),
            ("/api/commands/", "a-cmd".into()),
            ("/api/skills/", "a-skill".into()),
            ("/api/agents/", "a-agent".into()),
            ("/api/runners/", runner.id.to_string()),
            ("/api/tokens/", token.record.id.to_string()),
            ("/api/runs/", run),
            ("/api/vars/", "A_VAR".into()),
        ],
    })
}

#[tokio::test]
async fn a_member_never_reaches_another_members_objects() -> Result<()> {
    let h = setup().await?;
    let a = alices(&h).await?;
    let (_, bob) = h.cookie_for(&["member"]).await?;
    let mut walked = 0;
    for r in ROUTES.iter().filter(|r| r.public.is_none()) {
        let Some((prefix, id)) = a.ids.iter().find(|(p, _)| r.path.starts_with(p)) else {
            continue;
        };
        let body_less = matches!(r.method, "GET" | "DELETE")
            || r.path.ends_with("/revoke")
            || r.path.ends_with("/cancel");
        if !body_less {
            continue;
        }
        let rest = &r.path[prefix.len()..];
        let tail = rest
            .split_once('/')
            .map(|(_, t)| format!("/{t}"))
            .unwrap_or_default();
        let path = format!("{prefix}{id}{tail}");
        let (status, _) = as_cookie(&h, &bob, method(r), &path, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{} {path}", r.method);
        walked += 1;
    }
    assert!(walked >= 27, "walked only {walked} routes");
    // Everything is still there for its owner.
    let (status, _) = as_cookie(&h, &a.cookie, Method::GET, "/api/scripts/a-script", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        h.stores
            .command()
            .get(Scope::User(a.owner), &"a-cmd".parse()?)
            .await?
            .is_some()
    );
    h.db.teardown().await
}
