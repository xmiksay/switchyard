//! The fake GitLab of `forge_e2e` (Fáze 10): the notes API and a dumb-HTTP git repository
//! `grp/app` behind the plugin's token, on loopback; and the example pack adapted to the test
//! runner and the fake CLI.

use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

use switchyard::pack::Pack;

use super::TOKEN;
use crate::exec_support::git;

/// A note the fake GitLab received.
#[derive(Debug, Clone)]
pub struct Note {
    pub path: String,
    pub body: Value,
    pub token: Option<String>,
}

pub struct FakeGitlab {
    /// `http://127.0.0.1:<port>`
    pub origin: String,
    pub notes: Arc<Mutex<Vec<Note>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FakeGitlab {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl FakeGitlab {
    pub fn notes(&self) -> Vec<Note> {
        self.notes.lock().map(|n| n.clone()).unwrap_or_default()
    }

    /// Waits until at least `n` notes arrived; them.
    pub async fn wait_notes(&self, n: usize) -> Result<Vec<Note>> {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            let notes = self.notes();
            if notes.len() >= n {
                return Ok(notes);
            }
            anyhow::ensure!(
                std::time::Instant::now() < until,
                "only {} notes",
                notes.len()
            );
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }
}

async fn note(
    State(notes): State<Arc<Mutex<Vec<Note>>>>,
    Path((project, kind, iid)): Path<(String, String, u64)>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let token = headers
        .get("private-token")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let mut n = notes.lock().unwrap_or_else(|e| e.into_inner());
    n.push(Note {
        path: format!("{project}/{kind}/{iid}"),
        body,
        token,
    });
    (StatusCode::CREATED, Json(json!({"id": n.len()})))
}

pub async fn fake_gitlab() -> FakeGitlab {
    use base64::Engine;
    let basic = base64::engine::general_purpose::STANDARD.encode(format!("oauth2:{TOKEN}"));
    let served = git::Served {
        root: git::bare_repo(),
        require: Some(format!("Basic {basic}")),
    };
    let notes = Arc::new(Mutex::new(Vec::new()));
    let app = Router::new()
        .route("/grp/app.git/{*path}", get(git::file))
        .with_state(served)
        .merge(
            Router::new()
                .route("/api/v4/projects/{project}/{kind}/{iid}/notes", post(note))
                .with_state(Arc::clone(&notes)),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    FakeGitlab {
        origin: format!("http://{addr}"),
        notes,
        task,
    }
}

/// The example pack, its agent adapted to the tests: the fake CLI on the `test` runner, a 2 s
/// idle timeout, and its checkout on `origin` (the plugin instance's) when given.
pub fn example(yaml: &str, origin: Option<&str>) -> Result<Pack> {
    let mut p: Pack = serde_norway::from_str(yaml)?;
    for agent in p.agents.values_mut() {
        let mut v = serde_json::to_value(&*agent)?;
        v["model"] = json!("claude-fake");
        v["max_budget_usd"] = json!(1.0);
        v["runner"] = json!({"labels": ["test"]});
        v["max_duration_ms"] = json!(30000);
        v["queue_ttl_ms"] = json!(5000);
        v["idle_timeout_ms"] = json!(2000);
        if let (Some(origin), Some(url)) = (origin, v["setup"][0]["checkout"]["url"].as_str()) {
            let path = url
                .split_once("://")
                .and_then(|(_, rest)| rest.find('/').map(|i| rest[i..].to_owned()))
                .context("a url path")?;
            v["setup"][0]["checkout"]["url"] = json!(format!("{origin}{path}"));
        }
        *agent = serde_json::from_value(v)?;
    }
    Ok(p)
}
