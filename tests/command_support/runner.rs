//! An in-process runner for the command tests (roadmap Fáze 6): the world's router served on a
//! real loopback port (the runner needs a WebSocket), and the **real** daemon
//! (`runner::daemon::run`) as a task, its shim the built `switchyard`, its working directory
//! under the target directory. Heartbeat 200 ms, lease TTL 1 s.

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, bail};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

use switchyard::config::Config;
use switchyard::exec::{CommandConfig, RunnerExecutor};
use switchyard::model::Scope;
use switchyard::runner::RunnerConfig;
use switchyard::runner::daemon::{DaemonConfig, config::connect_url};
use switchyard::server::build_router;

use crate::nested_support::World;

pub const LEASE_TTL: Duration = Duration::from_secs(1);

/// Speeds the world's runner settings up for tests and serves it on a loopback port.
pub async fn serve(w: &mut World, runners: RunnerConfig) -> Result<SocketAddr> {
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
    w.router = build_router(w.state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let router = w.router.clone();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    Ok(addr)
}

pub fn fast() -> RunnerConfig {
    RunnerConfig {
        heartbeat: Duration::from_millis(200),
        lease_ttl: LEASE_TTL,
        ..RunnerConfig::default()
    }
}

/// A registered runner and its token.
pub async fn register(
    w: &World,
    name: &str,
    scope: Scope,
    labels: &[&str],
) -> Result<(Uuid, String)> {
    let labels: BTreeSet<String> = labels.iter().map(|l| (*l).to_owned()).collect();
    let (runner, token) = w
        .stores
        .runner()
        .create(name, scope, &labels, None, Duration::from_secs(86_400))
        .await?;
    Ok((runner.id, token))
}

pub fn token_file(token: &str) -> Result<PathBuf> {
    let dir =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("sy-runner-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("token");
    std::fs::write(&path, token)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    Ok(path)
}

/// A running daemon.
pub struct Daemon {
    pub id: Uuid,
    pub token_file: PathBuf,
    pub task: JoinHandle<Result<()>>,
    stop: Option<oneshot::Sender<()>>,
}

impl Daemon {
    /// A clean stop (SIGTERM's path).
    pub async fn stop(mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        let _ = self.task.await;
    }
}

/// Starts the real daemon for runner `id` and waits until the server sees it online.
pub async fn start(
    w: &World,
    addr: SocketAddr,
    id: Uuid,
    token: &str,
    capacity: usize,
) -> Result<Daemon> {
    let token_file = token_file(token)?;
    let cfg = DaemonConfig {
        connect_url: connect_url(&format!("http://{addr}"))?,
        token_file: token_file.clone(),
        exec: CommandConfig {
            max_concurrent: capacity,
            workdir: PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
                .join(format!("sy-cmd-{}", Uuid::new_v4())),
            grace: Duration::from_millis(500),
            shim: Some(PathBuf::from(env!("CARGO_BIN_EXE_switchyard"))),
            ..CommandConfig::default()
        },
        claude: switchyard::agent::runtime::ClaudeConfig {
            program: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/fake_claude/claude"),
            server: format!("http://{addr}").parse()?,
            config_dir: None,
            passthrough: Default::default(),
        },
    };
    let (stop, stopped) = oneshot::channel::<()>();
    let task = tokio::spawn(switchyard::runner::daemon::run(cfg, async move {
        let _ = stopped.await;
    }));
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while !w.state.hub.status(id).0 {
        if std::time::Instant::now() > until {
            bail!("the runner never came online");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Ok(Daemon {
        id,
        token_file,
        task,
        stop: Some(stop),
    })
}

/// Registers and starts a runner in one go.
pub async fn runner(
    w: &World,
    addr: SocketAddr,
    name: &str,
    scope: Scope,
    labels: &[&str],
    capacity: usize,
) -> Result<Daemon> {
    let (id, token) = register(w, name, scope, labels).await?;
    start(w, addr, id, &token, capacity).await
}
