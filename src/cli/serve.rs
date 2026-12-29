//! `switchyard serve` — waits for the leader lock (one instance per database, `db::Leader`),
//! migrates on the leader's session, builds [`AppState`], starts
//! the background retention sweep (`server::retention`), the runs supervisor
//! (`server::runs_supervisor`: leftover runs `interrupted`, cancels swept) and the trigger loops
//! (`server::triggers`: deliveries and firings recovered, the hook dispatcher, the scheduler),
//! binds, and serves until ctrl-c, SIGTERM or the loss of the leader lock (the runs supervisor
//! watches it every 5 s). On any of them the loops that act for the leader stop first, then
//! in-flight requests drain for at most [`DRAIN_TIMEOUT`]; a lost lock ends the process with an
//! error, so the orchestrator restarts it as a waiting instance. It runs no process itself: commands go to runners
//! (`/runner/connect`, Rozhodnutí 6/O1); a restart interrupts their runs (R6/O2), and on shutdown
//! every runner is told to cancel its leases. It still turns itself non-dumpable.
//!
//! Refuses to start with no login at all: OIDC (`SY_OIDC_*`, production) or the dev/test
//! password form (`SY_PASSWORD_LOGIN=true`).

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use axum::Router;
use tokio::net::TcpListener;
use tokio::task::AbortHandle;

use crate::config::Config;
use crate::db;
use crate::http::{HickoryDns, SsrfPolicy, UpstreamPool};
use crate::resolve::PlanCache;
use crate::runner::Hub;
use crate::server::{AppState, build_router, retention, runs_supervisor, triggers};

/// How long in-flight requests may finish after a shutdown signal. SSE streams and `?wait=`
/// long-polls have no limit of their own, and a lost leader must not linger.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(10);

pub async fn run() -> Result<()> {
    let cfg = Config::from_env()?;
    // Defence in depth (Fáze 4/T6, kept with runners): non-dumpable, the server's
    // `/proc/<pid>/{environ,mem}` (SY_SECRET_KEYS, DATABASE_URL) is root's and no other process
    // of the same uid can ptrace it.
    #[cfg(target_os = "linux")]
    nix::sys::prctl::set_dumpable(false).context("making the server non-dumpable")?;
    cfg.log_summary();
    if cfg.oidc.is_none() && !cfg.password_login {
        bail!(
            "no login is configured: set SY_OIDC_ISSUER/SY_OIDC_CLIENT_ID/SY_OIDC_CLIENT_SECRET \
             (production), or SY_PASSWORD_LOGIN=true for local development"
        );
    }
    if cfg.password_login {
        crate::store::warm_password_dummy();
    }

    let leader = Arc::new(db::Leader::acquire(cfg.database_url.expose_for_connection()).await?);
    tracing::info!("holding the leader lock");
    db::run_migrations_locked(&leader.conn)
        .await
        .context("running startup migrations")?;
    let conn = db::connect(cfg.database_url.expose_for_connection()).await?;

    let cfg = Arc::new(cfg);
    let upstream = Arc::new(UpstreamPool::new(
        Arc::new(HickoryDns::new()),
        SsrfPolicy {
            allow_loopback: cfg.allow_loopback_upstream,
        },
    ));
    let plans = Arc::new(PlanCache::new());
    let mut state = AppState::new(conn.clone(), cfg.clone(), upstream, plans)
        .context("building the external-app token client")?
        .with_leader(leader);
    if let Some(k8s) = &cfg.runners.k8s {
        let api = crate::k8s::rest::RestK8s::new(k8s).context("the k8s API client")?;
        state = state.with_k8s(Arc::new(api));
    }
    let retention_task = retention::spawn(conn.clone(), cfg.clone());
    let runs = crate::store::RunStore::new(conn);
    runs_supervisor::interrupt_leftovers(&runs).await;
    triggers::recover(&state.stores()).await;
    crate::versioning::problems::warn_space_problems(&state.stores()).await;
    drop(runs);
    // The k8s pool joins the hub after the leftovers are interrupted (its reconcile deletes
    // their Jobs); it acts for the leader.
    let k8s_task = crate::k8s::pool::attach(&state).await;
    let dispatcher_task = triggers::dispatcher::spawn(state.clone());
    let scheduler_task = triggers::scheduler::spawn(state.clone());
    // What acts for the leader; stopped before draining, on any shutdown.
    let mut acting = vec![
        retention_task.abort_handle(),
        dispatcher_task.abort_handle(),
        scheduler_task.abort_handle(),
    ];
    acting.extend(k8s_task.as_ref().map(|t| t.abort_handle()));
    let supervisor_task = runs_supervisor::spawn(state.clone(), acting.clone());

    let commands = state.commands.clone();
    let hub = state.hub.clone();
    let shutdown = state.shutdown.clone();
    let router = build_router(state);
    let listener = TcpListener::bind(cfg.bind_addr())
        .await
        .with_context(|| format!("binding {}", cfg.bind_addr()))?;

    tracing::info!(bind = %cfg.bind_addr(), "switchyard listening");
    // Printed rather than logged: it is the next thing someone needs, not a diagnostic. Without
    // a header the client authenticates through OAuth — the 401 advertises the authorization
    // server — which is why no token appears here; `switchyard token mint` prints the header form.
    // Two lines, not one: `/mcp` (the control plane) and `/mcp/{slug}` (a curated endpoint) are
    // separate surfaces for separate agents now (see `server::mcp`'s module doc) — an operator
    // setting up Claude Code needs to know both exist and pick the one they mean.
    println!(
        "claude mcp add --transport http switchyard-factory {}/mcp   # define services/api_calls/scripts/endpoints",
        cfg.base_url
    );
    println!(
        "claude mcp add --transport http switchyard {}/mcp/<slug>   # use a curated endpoint's tools",
        cfg.base_url
    );

    let stopping = Stopping {
        acting,
        hub,
        drain: DRAIN_TIMEOUT,
    };
    serve_until(listener, router, shutdown_signal(shutdown), stopping).await?;

    // The supervisor returns on its own only when the lock was lost.
    let leader_lost = supervisor_task.is_finished();
    // The sweep loop never returns on its own (it only exits via cancellation), so it must be
    // stopped explicitly here rather than left running past the server it belongs to.
    retention_task.abort();
    supervisor_task.abort();
    dispatcher_task.abort();
    scheduler_task.abort();
    if let Some(t) = &k8s_task {
        t.abort();
    }
    // Every runner is told to cancel what it runs for this server (R6/O2).
    commands.shutdown().await;

    if leader_lost {
        bail!("the leader lock was lost; exiting so a restart waits for it again");
    }
    Ok(())
}

/// What a shutdown stops before the server drains.
pub struct Stopping {
    /// The tasks that act for the leader: aborted first.
    pub acting: Vec<AbortHandle>,
    /// Every runner is told to cancel every lease while its session still runs (R6/O2).
    pub hub: Arc<Hub>,
    /// How long in-flight requests may still finish.
    pub drain: Duration,
}

/// Serves `router` until `signal` resolves; then stops `stopping.acting`, cancels every lease
/// and lets in-flight requests drain for at most `stopping.drain`.
pub async fn serve_until(
    listener: TcpListener,
    router: Router,
    signal: impl Future<Output = ()> + Send + 'static,
    stopping: Stopping,
) -> Result<()> {
    let Stopping { acting, hub, drain } = stopping;
    let (draining, drain_started) = tokio::sync::oneshot::channel::<()>();
    let serving = axum::serve(listener, router)
        .with_graceful_shutdown(async move {
            signal.await;
            for task in &acting {
                task.abort();
            }
            hub.cancel_all();
            let _ = draining.send(());
        })
        .into_future();
    let drain_cap = async {
        if drain_started.await.is_err() {
            std::future::pending::<()>().await;
        }
        tokio::time::sleep(drain).await;
    };
    tokio::select! {
        served = serving => served.context("serving")?,
        () = drain_cap => tracing::warn!("in-flight requests did not finish in time; stopping"),
    }
    Ok(())
}

/// Waits for ctrl-c, SIGTERM (what k8s sends) or `shutdown` (the leader lock was lost) so
/// `axum::serve` shuts down gracefully (finishing in-flight requests) instead of being killed
/// mid-response.
async fn shutdown_signal(shutdown: Arc<tokio::sync::Notify>) {
    let ctrl_c = async {
        if let Err(e) = tokio::signal::ctrl_c().await {
            tracing::error!(error = %e, "failed to install ctrl-c handler");
            std::future::pending::<()>().await;
        }
    };
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(e) => {
                tracing::error!(error = %e, "failed to install the SIGTERM handler");
                std::future::pending::<()>().await;
            }
        }
    };
    tokio::select! {
        () = ctrl_c => tracing::info!("ctrl-c: shutting down"),
        () = term => tracing::info!("SIGTERM: shutting down"),
        () = shutdown.notified() => {}
    }
}
