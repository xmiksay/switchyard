//! `k8s::rest::RestK8s` against a fake Kubernetes API (roadmap Fáze 9): the paths and queries of
//! its five calls, the Job body passed through, the bearer token read again after its file
//! changed (a rotated projected token), and `403`/`404`/`409` mapped to their errors.

use std::sync::{Arc, Mutex};

use anyhow::Result;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

use switchyard::config::LoggedUrl;
use switchyard::k8s::K8sConfig;
use switchyard::k8s::api::{JobInfo, K8sApi, K8sError};
use switchyard::k8s::rest::RestK8s;

#[derive(Default)]
struct Fake {
    /// `(method path?query, Authorization)` of every call.
    calls: Mutex<Vec<(String, String)>>,
    /// The status the next create answers (`0`: success).
    fail_next: Mutex<u16>,
    bodies: Mutex<Vec<Value>>,
}

type S = State<Arc<Fake>>;

fn record(f: &Fake, what: String, headers: &HeaderMap) {
    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    f.calls.lock().unwrap().push((what, auth));
}

fn refusal(f: &Fake) -> Option<(StatusCode, Json<Value>)> {
    let status = std::mem::take(&mut *f.fail_next.lock().unwrap());
    (status != 0).then(|| {
        (
            StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            Json(json!({"kind": "Status", "message": "jobs.batch is forbidden: no"})),
        )
    })
}

async fn create_job(State(f): S, h: HeaderMap, Json(b): Json<Value>) -> (StatusCode, Json<Value>) {
    record(&f, "POST jobs".into(), &h);
    if let Some(r) = refusal(&f) {
        return r;
    }
    f.bodies.lock().unwrap().push(b.clone());
    let name = b["metadata"]["name"].clone();
    (
        StatusCode::CREATED,
        Json(json!({"metadata": {"name": name, "uid": "uid-1"}})),
    )
}

async fn create_secret(State(f): S, h: HeaderMap, Json(b): Json<Value>) -> StatusCode {
    record(&f, "POST secrets".into(), &h);
    f.bodies.lock().unwrap().push(b);
    StatusCode::CREATED
}

async fn delete_job(
    State(f): S,
    h: HeaderMap,
    Path(name): Path<String>,
    RawQuery(q): RawQuery,
) -> (StatusCode, Json<Value>) {
    record(
        &f,
        format!("DELETE jobs/{name}?{}", q.unwrap_or_default()),
        &h,
    );
    if name == "gone" {
        return (StatusCode::NOT_FOUND, Json(json!({"message": "not found"})));
    }
    (StatusCode::OK, Json(json!({})))
}

async fn list_jobs(State(f): S, h: HeaderMap, RawQuery(q): RawQuery) -> Json<Value> {
    record(&f, format!("GET jobs?{}", q.unwrap_or_default()), &h);
    let lease = uuid::Uuid::from_u128(7);
    Json(json!({"items": [
        {"metadata": {"name": "sy-a", "labels": {"switchyard.io/lease": lease.to_string()}}},
        {"metadata": {"name": "sy-b", "labels": {}}},
    ]}))
}

async fn pods(State(f): S, h: HeaderMap, RawQuery(q): RawQuery) -> Json<Value> {
    record(&f, format!("GET pods?{}", q.unwrap_or_default()), &h);
    Json(json!({"items": [{"status": {"phase": "Pending",
        "containerStatuses": [{"state": {"waiting": {"reason": "ImagePullBackOff"}}}]}}]}))
}

#[tokio::test]
async fn rest_k8s_calls_the_api_and_maps_its_errors() -> Result<()> {
    let fake = Arc::new(Fake::default());
    let ns = "/apis/batch/v1/namespaces/sy-test/jobs";
    let app = Router::new()
        .route(ns, post(create_job).get(list_jobs))
        .route(&format!("{ns}/{{name}}"), delete(delete_job))
        .route("/api/v1/namespaces/sy-test/secrets", post(create_secret))
        .route("/api/v1/namespaces/sy-test/pods", get(pods))
        .with_state(Arc::clone(&fake));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let dir = std::env::temp_dir().join(format!("sy-k8s-rest-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir)?;
    let token = dir.join("token");
    std::fs::write(&token, "first\n")?;
    let mut cfg = K8sConfig::for_tests(1);
    cfg.api_url = LoggedUrl::new("SY_K8S_API_URL", format!("http://{addr}/"))?;
    cfg.token_file = token.clone();
    cfg.ca_file = dir.join("no-ca.crt");
    let api = RestK8s::new(&cfg)?;

    let job = api
        .create_job(&json!({"metadata": {"name": "sy-1"}, "spec": {}}))
        .await?;
    assert_eq!((job.name.as_str(), job.uid.as_str()), ("sy-1", "uid-1"));
    std::fs::write(&token, "second")?;
    api.create_secret(&json!({"metadata": {"name": "sy-1"}}))
        .await?;
    api.delete_job("sy-1").await?;
    api.delete_job("gone").await?;
    let jobs = api.list_jobs("a=b,c=d").await?;
    assert_eq!(
        jobs,
        vec![
            JobInfo {
                name: "sy-a".into(),
                lease: Some(uuid::Uuid::from_u128(7)),
            },
            JobInfo {
                name: "sy-b".into(),
                lease: None,
            },
        ]
    );
    let pods = api.job_pods("sy-1").await?;
    assert_eq!(pods[0].waiting_reason.as_deref(), Some("ImagePullBackOff"));

    *fake.fail_next.lock().unwrap() = 403;
    let refused = api.create_job(&json!({"metadata": {"name": "x"}})).await;
    assert_eq!(
        refused,
        Err(K8sError::Forbidden("jobs.batch is forbidden: no".into()))
    );
    *fake.fail_next.lock().unwrap() = 409;
    assert!(matches!(
        api.create_job(&json!({"metadata": {"name": "x"}})).await,
        Err(K8sError::Conflict(_))
    ));
    *fake.fail_next.lock().unwrap() = 500;
    assert!(matches!(
        api.create_job(&json!({"metadata": {"name": "x"}})).await,
        Err(K8sError::Api { status: 500, .. })
    ));

    let calls = fake.calls.lock().unwrap().clone();
    let what: Vec<&str> = calls.iter().map(|(w, _)| w.as_str()).collect();
    assert_eq!(
        &what[..6],
        [
            "POST jobs",
            "POST secrets",
            "DELETE jobs/sy-1?propagationPolicy=Background",
            "DELETE jobs/gone?propagationPolicy=Background",
            "GET jobs?labelSelector=a%3Db%2Cc%3Dd",
            "GET pods?labelSelector=job-name%3Dsy-1",
        ]
    );
    assert_eq!(calls[0].1, "Bearer first");
    assert_eq!(calls[1].1, "Bearer second", "the token is read again");
    assert_eq!(
        fake.bodies.lock().unwrap()[0]["metadata"]["name"],
        json!("sy-1")
    );

    std::fs::remove_file(&token)?;
    assert!(matches!(api.delete_job("sy-1").await, Err(K8sError::Io(_))));
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}
