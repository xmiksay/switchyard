//! `switchyard serve` — connects, migrates under the advisory lock, builds [`AppState`], starts
//! the background retention sweep (`server::retention`), the runs supervisor
//! (`server::runs_supervisor`: leftover runs `interrupted`, cancels swept) and the trigger loops
//! (`server::triggers`: deliveries and firings recovered, the hook dispatcher, the scheduler),
//! binds, and serves until ctrl-c. Before anything runs it turns the process non-dumpable and
//! clears the commands' working directories (Fáze 4); on shutdown it kills every live command.
//!
//! Refuses to start with no login at all: OIDC (`SY_OIDC_*`, production) or the dev/test
//! password form (`SY_PASSWORD_LOGIN=true`).

use std::sync::Arc;

use anyhow::{Context, Result, bail};
use tokio::net::TcpListener;

use crate::config::Config;
use crate::db;
use crate::http::{HickoryDns, SsrfPolicy, UpstreamPool};
use crate::resolve::PlanCache;
use crate::server::{AppState, build_router, retention, runs_supervisor, triggers};

pub async fn run() -> Result<()> {
    let cfg = Config::from_env()?;
    // T6 (roadmap Fáze 4): a command runs as this server's uid; non-dumpable, the server's
    // `/proc/<pid>/{environ,mem}` (SY_SECRET_KEYS, DATABASE_URL) is root's and no process of the
    // same uid can ptrace it. Not inherited across a command's execve.
    #[cfg(target_os = "linux")]
    nix::sys::prctl::set_dumpable(false).context("making the server non-dumpable")?;
    cfg.log_summary();
    if cfg.oidc.is_none() && !cfg.password_login {
        bail!(
            "no login is configured: set SY_OIDC_ISSUER/SY_OIDC_CLIENT_ID/SY_OIDC_CLIENT_SECRET \
             (production), or SY_PASSWORD_LOGIN=true for local development"
        );
    }

    let conn = db::connect(&cfg.database_url).await?;
    db::run_migrations_locked(&conn)
        .await
        .context("running startup migrations")?;

    let cfg = Arc::new(cfg);
    let upstream = Arc::new(UpstreamPool::new(
        Arc::new(HickoryDns::new()),
        SsrfPolicy {
            allow_loopback: cfg.allow_loopback_upstream,
        },
    ));
    let plans = Arc::new(PlanCache::new());
    let state = AppState::new(conn.clone(), cfg.clone(), upstream, plans)
        .context("building the external-app token client")?;
    let retention_task = retention::spawn(conn.clone(), cfg.clone());
    let runs = crate::store::RunStore::new(conn);
    runs_supervisor::interrupt_leftovers(&runs).await;
    // Whatever a previous process left of its commands' working directories goes now.
    crate::exec::LocalExecutor::new(cfg.commands.clone())
        .clean_workdir()
        .with_context(|| format!("cleaning {}", cfg.commands.workdir.display()))?;
    triggers::recover(&state.stores()).await;
    let supervisor_task = runs_supervisor::spawn(runs, state.runs.clone());
    let dispatcher_task = triggers::dispatcher::spawn(state.clone());
    let scheduler_task = triggers::scheduler::spawn(state.clone());

    let commands = state.commands.clone();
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

    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("serving")?;

    // The sweep loop never returns on its own (it only exits via cancellation), so it must be
    // stopped explicitly here rather than left running past the server it belongs to.
    retention_task.abort();
    supervisor_task.abort();
    dispatcher_task.abort();
    scheduler_task.abort();
    // No command outlives the server.
    commands.shutdown().await;

    Ok(())
}

/// Waits for ctrl-c so `axum::serve` shuts down gracefully (finishing in-flight requests)
/// instead of being killed mid-response.
async fn shutdown_signal() {
    if let Err(e) = tokio::signal::ctrl_c().await {
        tracing::error!(error = %e, "failed to install ctrl-c handler; shutting down anyway");
    }
}
