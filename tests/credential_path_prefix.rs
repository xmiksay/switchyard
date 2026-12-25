//! Rozhodnutí 5/O3: a `token` authorization may place its credential as a path prefix
//! (`/bot{token}`, Telegram). The token reaches the upstream and nothing else: no `runs` or
//! `run_calls` column, no log line, no error a caller sees — also when the request fails or an
//! upstream redirects to a URL that spells the token out.

mod api_support;
mod common;
mod fixture;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::sync::{Mutex, Once};

use anyhow::Result;
use axum::http::{Method, StatusCode};
use sea_orm::{ConnectionTrait, Statement};
use serde_json::{Value, json};

use switchyard::model::{
    Access, ApiCall, Budgets, EndpointDef, EndpointItem, Origin, Pagination, Service, Slug,
};

use api_support::{Harness, admin, setup};
use fixture::{Behavior, Fixture};

const TOKEN: &str = "123456:AAE-path-prefix-secret_value";

static LOG: Mutex<Vec<u8>> = Mutex::new(Vec::new());
static INIT: Once = Once::new();

struct Captured;

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        LOG.lock().expect("log lock").extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Every log line of this test binary, at TRACE, into [`LOG`] (the `log` crate too).
fn capture_logs() {
    INIT.call_once(|| {
        let _ = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(|| Captured)
            .try_init();
    });
}

fn slug(s: &str) -> Slug {
    s.parse().expect("valid slug")
}

async fn seed(h: &Harness, name: &str, base_url: url::Url) -> Result<()> {
    let service = Service {
        scope: h.admin_scope(),
        slug: slug(name),
        base_url: base_url.clone(),
        origin_allowlist: BTreeSet::from([Origin::of(&base_url)?]),
        default_headers: BTreeMap::new(),
        timeout_ms: 5_000,
        max_concurrency: 4,
        rate_limit_per_min: None,
        max_response_bytes: 1_000_000,
    };
    h.stores.service().create(&service).await?;
    common::instance_for(&h.stores, &service).await?;
    let (status, resp) = admin(
        h,
        Method::PUT,
        &format!("/api/instances/{name}-inst"),
        Some(json!({
            "service": name,
            "authorization": "bot-token",
            "bound_origin": Origin::of(&base_url)?.to_string(),
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resp:?}");
    for (call, path) in [("get-me", "/getMe"), ("redirected", "/redir")] {
        h.stores
            .api_call()
            .create(
                &ApiCall {
                    scope: h.admin_scope(),
                    slug: slug(&format!("{name}-{call}")),
                    service_slug: slug(name),
                    method: http::Method::GET,
                    path_template: path.to_owned(),
                    query_fixed: BTreeMap::new(),
                    body_template: None,
                    access: Access::Read,
                    idempotent: true,
                    projection: None,
                    pagination: Pagination::None,
                    timeout_ms: None,
                    max_response_bytes: None,
                    params: vec![],
                    description: None,
                },
                &BTreeSet::new(),
            )
            .await?;
    }
    h.stores
        .endpoint()
        .create(&EndpointDef {
            scope: h.admin_scope(),
            slug: slug(&format!("{name}-ep")),
            items: vec![EndpointItem::Instance(slug(&format!("{name}-inst")))],
            write_ceiling: Access::Read,
            budgets: Budgets::default(),
            instructions: None,
            enabled: true,
            aliases: BTreeMap::new(),
        })
        .await?;
    Ok(())
}

async fn test_run(h: &Harness, call: &str, endpoint: &str) -> Value {
    let (status, body) = admin(
        h,
        Method::POST,
        &format!("/api/api_calls/{call}/test"),
        Some(json!({"args": {}, "endpoint": endpoint})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    body
}

/// Every column of every `runs` and `run_calls` row, as text.
async fn audit_text(h: &Harness) -> Result<String> {
    let mut out = String::new();
    for table in ["runs", "run_calls"] {
        let rows =
            h.db.conn
                .query_all(Statement::from_string(
                    h.db.conn.get_database_backend(),
                    format!("SELECT row_to_json(t)::text AS j FROM {table} t"),
                ))
                .await?;
        for r in rows {
            out.push_str(&r.try_get::<String>("", "j")?);
        }
    }
    Ok(out)
}

#[tokio::test]
async fn the_token_reaches_the_upstream_and_no_record_log_or_error() -> Result<()> {
    capture_logs();
    let Some(h) = setup().await? else {
        return Ok(());
    };
    let fixture = Fixture::start().await;
    fixture.set(
        &format!("/bot{TOKEN}/getMe"),
        Behavior::Json(json!({"ok": true})),
    );
    // An upstream redirecting to a URL that spells the token out.
    fixture.set(
        &format!("/bot{TOKEN}/redir"),
        Behavior::Redirect {
            status: 302,
            location: format!("/bot{TOKEN}/getMe"),
        },
    );

    let (status, resp) = admin(
        &h,
        Method::POST,
        "/api/authorizations",
        Some(json!({
            "slug": "bot-token", "kind": "token", "credential": TOKEN,
            "placement": "path_prefix", "value_template": "/bot{token}",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{resp:?}");
    assert_eq!(resp["placement"], json!("path_prefix"));
    seed(&h, "tg", fixture.base_url()).await?;

    let ok = test_run(&h, "tg-get-me", "tg-ep").await;
    assert_eq!(ok["outcome"], json!("ok"), "{ok:?}");
    let redirected = test_run(&h, "tg-redirected", "tg-ep").await;
    assert_eq!(redirected["outcome"], json!("ok"), "{redirected:?}");
    let seen: Vec<String> = fixture
        .seen()
        .into_iter()
        .map(|s| s.raw_path_and_query)
        .collect();
    assert_eq!(
        seen,
        vec![
            format!("/bot{TOKEN}/getMe"),
            format!("/bot{TOKEN}/redir"),
            format!("/bot{TOKEN}/getMe"),
        ]
    );

    // A request that fails in transport: nothing listens on the port.
    let closed = std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?;
    let dead: url::Url = format!("http://127.0.0.1:{}", closed.port()).parse()?;
    seed(&h, "dead", dead).await?;
    let failed = test_run(&h, "dead-get-me", "dead-ep").await;
    assert_ne!(failed["outcome"], json!("ok"), "{failed:?}");

    for body in [&ok, &redirected, &failed] {
        assert!(!body.to_string().contains(TOKEN), "{body}");
        assert!(!body.to_string().contains("path-prefix-secret"), "{body}");
    }
    let audit = audit_text(&h).await?;
    assert!(audit.contains("/getMe"), "the calls were recorded: {audit}");
    assert!(!audit.contains("path-prefix-secret"), "{audit}");
    let (_, runs) = admin(&h, Method::GET, "/api/runs", None).await;
    assert!(!runs.to_string().contains("path-prefix-secret"));
    let logs = String::from_utf8_lossy(&LOG.lock().expect("log lock")).into_owned();
    assert!(!logs.is_empty(), "the log capture works");
    assert!(!logs.contains("path-prefix-secret"), "a log line leaked it");
    h.db.teardown().await
}

#[tokio::test]
async fn only_a_token_authorization_takes_a_path_prefix() -> Result<()> {
    let Some(h) = setup().await? else {
        return Ok(());
    };
    let (status, _) = admin(
        &h,
        Method::POST,
        "/api/authorizations",
        Some(json!({
            "slug": "bad-template", "kind": "token", "credential": "x",
            "placement": "path_prefix", "value_template": "bot{token}",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = admin(
        &h,
        Method::POST,
        "/api/authorizations",
        Some(json!({
            "slug": "bad-kind", "kind": "delegated", "flow": "obo",
            "placement": "path_prefix", "value_template": "/bot{token}",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    h.db.teardown().await
}
