//! Agents on the k8s pool (roadmap Fáze 9, Rozhodnutí 9): a oneshot agent with an image runs in a
//! Job against the fake `claude` with the same result and cost as on a daemon, and only an
//! agent's Job mounts the operator's Claude Secret; a session agent runs too, but its session
//! cannot continue once its run ended — the workspace went with the pod. An agent in a Job syncs
//! its memory up like one on a daemon (issue #65).

use crate::agent_support;
use crate::k8s_support;

use anyhow::{Context, Result};
use axum::http::StatusCode;
use serde_json::{Value, json};

use switchyard::pack::PackRunner;

use crate::common::versions;
use agent_support::session;
use k8s_support::{K8sWorld, Knobs, boxed};

fn on_k8s() -> PackRunner {
    PackRunner {
        labels: Default::default(),
        image: Some("node:22-slim".into()),
    }
}

async fn world() -> Result<K8sWorld> {
    let k = k8s_support::world(2, Knobs::default(), vec![boxed("plain-box", &["true"])]).await?;
    let mut reviewer = agent_support::reviewer();
    reviewer.runner = on_k8s();
    let mut chatty = session::chatty();
    chatty.runner = on_k8s();
    versions::put(
        &k.w.stores,
        k.w.admin_id,
        vec![
            versions::skill("review-pr", &agent_support::skill()),
            versions::agent("reviewer", &reviewer),
            versions::agent("chatty", &chatty),
        ],
    )
    .await?;
    Ok(k)
}

fn env_from(job: &Value) -> Value {
    job["spec"]["template"]["spec"]["containers"][0]["envFrom"].clone()
}

#[tokio::test]
async fn a_oneshot_agent_runs_in_a_job_with_the_claude_secret() -> Result<()> {
    let k = world().await?;
    let cookie = k.w.admin_cookie.clone();
    let (status, body) = agent_support::test_run(
        &k.w,
        &cookie,
        "reviewer",
        json!({"vars": {"scenario": "success"}, "prompt": "PR #7"}),
    )
    .await;
    assert!(status.is_success(), "{status} {body:?}");
    assert_eq!(body["status"], json!("succeeded"), "{body:?}");
    assert_eq!(body["value"], json!({"verdict": "approve", "findings": []}));
    assert_eq!(body["cost_usd"], json!(0.0123));
    let agent_job = body["exec"]["runner"]["job"]
        .as_str()
        .context("a Job")?
        .to_owned();

    let (_, plain) = crate::command_support::test_run(&k.w, &cookie, "plain-box", json!({})).await;
    assert_eq!(plain["status"], json!("succeeded"), "{plain:?}");
    let command_job = plain["exec"]["runner"]["job"]
        .as_str()
        .context("a Job")?
        .to_owned();

    let created = k.fake.created.lock().unwrap().clone();
    let by_name = |name: &str| {
        created
            .iter()
            .find(|j| j["metadata"]["name"] == json!(name))
            .cloned()
            .unwrap_or_default()
    };
    assert_eq!(
        env_from(&by_name(&agent_job)),
        json!([{"secretRef": {"name": "claude-login", "optional": true}}])
    );
    assert!(
        env_from(&by_name(&command_job)).is_null(),
        "a command gets no Claude login"
    );
    k.w.db.teardown().await
}

#[tokio::test]
async fn a_session_on_k8s_ends_without_a_continuation() -> Result<()> {
    let k = world().await?;
    let id = session::start(&k.w, &k.w.admin_cookie, "turn", "").await?;
    let v = session::wait(&k.w, &id, session::ended).await?;
    assert_eq!(v["turns"], json!(1), "{v:#}");
    assert!(v["resumable_until"].is_null(), "{v:#}");
    let run = session::run(&k.w, &id).await?;
    assert!(run["exec"]["runner"]["job"].is_string(), "{run:#}");
    let (status, body) = session::send(&k.w, &k.w.admin_cookie, &id, "more").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body:?}");
    assert_eq!(body["error"], json!("session_not_resumable"));
    k.w.db.teardown().await
}

#[tokio::test]
async fn an_agent_in_a_job_syncs_its_memory_up() -> Result<()> {
    use base64::Engine;
    let k = world().await?;
    let text = "# From the pod\nremembered";
    let b64 = base64::engine::general_purpose::STANDARD.encode(text);
    let (status, body) = agent_support::test_run(
        &k.w,
        &k.w.admin_cookie,
        "reviewer",
        json!({"vars": {"scenario": "success", "extra": format!("memwrite:pod/{b64}")}, "prompt": "PR #7"}),
    )
    .await;
    assert!(status.is_success(), "{status} {body:?}");
    assert_eq!(body["status"], json!("succeeded"), "{body:?}");
    assert!(body["exec"]["runner"]["job"].is_string(), "{body:#}");
    let stored =
        k.w.stores
            .memory()
            .get(&crate::memory_support::live("reviewer"), "pod")
            .await?
            .context("stored")?;
    assert_eq!(stored.content.as_deref(), Some(text));
    k.w.db.teardown().await
}
