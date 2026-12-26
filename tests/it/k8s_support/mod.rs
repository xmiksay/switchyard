//! The k8s pool's test world (roadmap Fáze 9): [`FakeK8s`], a `K8sApi` without a cluster whose
//! "pod" is the real `runner::daemon::job_mode::run` as a task — started once the token Secret
//! exists, with the token from it, connecting to the served world (the image is ignored; the
//! command runs through the built shim, an agent through the fake `claude`). Knobs:
//! [`Knobs::never_starts`] (the pod waits with that reason, or `ContainerCreating`),
//! [`Knobs::fail_create`] (the Job's create is refused) and [`Knobs::pod_dies_after`] (the pod's
//! task is killed that long after its start). `delete_job` kills the pod's task. Every call is
//! recorded.

pub mod fake;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, bail};
use axum::http::{Method, StatusCode};
use serde_json::Value;
use uuid::Uuid;

use switchyard::config::Config;
use switchyard::exec::{CommandConfig, RunnerExecutor};
use switchyard::k8s::K8sConfig;
use switchyard::k8s::api::K8sApi;
use switchyard::model::{Access, CommandDef, EndpointItem, Scope};
use switchyard::server::build_router;

use crate::command_support::runner;
use crate::common::versions;
use crate::nested_support::{World, endpoint};

pub use fake::{FakeK8s, Knobs};

/// A pod's start budget in the tests.
pub const START_TIMEOUT: Duration = Duration::from_secs(4);

/// The command world with a k8s pool.
pub struct K8sWorld {
    pub w: World,
    pub fake: Arc<FakeK8s>,
    /// The pool's runner row.
    pub pool: Uuid,
    pub addr: SocketAddr,
    /// A caller of endpoint `boxes`.
    pub token: String,
}

/// The command world (no daemon) served with a k8s pool of `capacity` over a [`FakeK8s`],
/// attached, and `cmds` on endpoint `boxes`.
pub async fn world(capacity: usize, knobs: Knobs, cmds: Vec<CommandDef>) -> Result<K8sWorld> {
    let (mut w, _) = crate::command_support::world_runner(None, &[]).await?;
    let (fake, pool, addr) = serve(&mut w, capacity, knobs).await?;
    let items = cmds
        .iter()
        .map(|c| EndpointItem::Command(c.slug.clone()))
        .collect();
    let mut ep = endpoint(Scope::Space, "boxes", items);
    ep.write_ceiling = Access::Write;
    let mut defs: Vec<_> = cmds.iter().map(versions::command).collect();
    defs.push(versions::endpoint(&ep));
    versions::put(&w.stores, w.admin_id, defs).await?;
    let (_, token) = w.user_token(&["member", "endpoint.boxes.call"]).await?;
    Ok(K8sWorld {
        w,
        fake,
        pool,
        addr,
        token,
    })
}

/// A space command for the pool: `script`, image `busybox:1.36`, no labels.
pub fn boxed(name: &str, script: &[&str]) -> CommandDef {
    let mut c = crate::command_support::command(name, script, Vec::new());
    c.runner.labels.clear();
    c.runner.image = Some("busybox:1.36".into());
    c
}

/// Starts `tool` of `boxes` without waiting; its run id.
pub async fn start(k: &K8sWorld, tool: &str, args: Value) -> String {
    let (status, body) =
        k.w.json(
            Method::POST,
            &format!("/api/v1/boxes/{tool}?wait=0"),
            Some(&k.token),
            None,
            Some(args),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body:?}");
    body["run_id"].as_str().unwrap_or_default().to_owned()
}

/// The run once it ended (10 s at most).
pub async fn ended(k: &K8sWorld, run_id: &str) -> Value {
    crate::command_support::wait_run(&k.w, &k.token, run_id, Duration::from_secs(10)).await
}

/// Serves `w` with the k8s pool over a [`FakeK8s`] on a new loopback port and attaches the pool.
pub async fn serve(
    w: &mut World,
    capacity: usize,
    knobs: Knobs,
) -> Result<(Arc<FakeK8s>, Uuid, SocketAddr)> {
    let mut k8s = K8sConfig::for_tests(capacity);
    k8s.start_timeout = START_TIMEOUT;
    k8s.claude_secret = Some("claude-login".into());
    let fake = Arc::new(FakeK8s::new(knobs));
    let (pool, addr) = serve_api(w, k8s, fake.clone(), "127.0.0.1:0").await?;
    // No lease exists yet: the pods it starts later connect here.
    fake.set_server(addr);
    Ok((fake, pool, addr))
}

/// Serves `w` with the k8s pool `k8s` over `api` on `bind` and attaches the pool; the pool's
/// runner row and the address served.
pub async fn serve_api(
    w: &mut World,
    k8s: K8sConfig,
    api: Arc<dyn K8sApi>,
    bind: &str,
) -> Result<(Uuid, SocketAddr)> {
    let mut runners = runner::fast();
    runners.k8s = Some(k8s);
    let cfg = Config {
        runners: runners.clone(),
        commands: CommandConfig {
            grace: Duration::from_millis(500),
            ..CommandConfig::default()
        },
        ..(*w.state.cfg).clone()
    };
    w.state.cfg = Arc::new(cfg);
    w.state.commands = Arc::new(RunnerExecutor::new(
        w.state.hub.clone(),
        w.stores.run(),
        &runners,
    ));
    w.state = w.state.clone().with_k8s(api);
    w.router = build_router(w.state.clone());
    let listener = tokio::net::TcpListener::bind(bind).await?;
    let addr: SocketAddr = listener.local_addr()?;
    let router = w.router.clone();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let Some(task) = switchyard::k8s::pool::attach(&w.state).await else {
        bail!("the k8s pool did not attach");
    };
    std::mem::forget(task);
    let pool = w.stores.runner().ensure_k8s_pool().await?.id;
    Ok((pool, addr))
}

/// Waits until `check` holds (or `within` passes); returns whether it did.
pub async fn eventually(within: Duration, mut check: impl FnMut() -> bool) -> bool {
    let until = std::time::Instant::now() + within;
    while std::time::Instant::now() < until {
        if check() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    check()
}
