//! `switchyard-runner` — the runner daemon (roadmap Fáze 6). Everything of substance lives in
//! `switchyard::runner::daemon` so tests can run it as a task.
//!
//! `switchyard-runner __exec …` (a command's shim, `exec::shim`) is handled before anything
//! else, exactly as in `switchyard`: the daemon's local executor runs its commands through its
//! own binary.

use std::path::PathBuf;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "switchyard-runner",
    version,
    about = "Runs switchyard commands as a runner"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Connect to the server and run the commands it hands out, until SIGTERM / ctrl-c.
    Daemon {
        /// The server's base URL (`SY_RUNNER_SERVER`).
        #[arg(long)]
        server: Option<String>,
        /// The file holding this runner's token (`SY_RUNNER_TOKEN_FILE`), mode 0600.
        #[arg(long)]
        token_file: Option<PathBuf>,
    },
    /// Copy this binary into DIR as `switchyard-runner` (a k8s Job's init container, Fáze 9).
    Install {
        /// The directory (a volume the job's container mounts).
        dir: PathBuf,
    },
}

async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = term.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

fn main() -> std::process::ExitCode {
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if args
        .get(1)
        .is_some_and(|a| a == switchyard::exec::shim::SUBCOMMAND)
    {
        let code = switchyard::exec::shim::run(&args[2..]);
        return std::process::ExitCode::from(code.clamp(0, 255) as u8);
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("starting the async runtime: {err}");
            return std::process::ExitCode::FAILURE;
        }
    };
    runtime.block_on(async {
        switchyard::observe::init_tracing();
        let cli = Cli::parse();
        let (server, token_file) = match cli.command {
            Command::Daemon { server, token_file } => (server, token_file),
            Command::Install { dir } => {
                return match switchyard::runner::install::install(&dir) {
                    Ok(path) => {
                        tracing::info!(path = %path.display(), "switchyard-runner installed");
                        std::process::ExitCode::SUCCESS
                    }
                    Err(err) => {
                        tracing::error!("{err:#}");
                        std::process::ExitCode::FAILURE
                    }
                };
            }
        };
        let cfg = match switchyard::runner::daemon::DaemonConfig::from_lookup(
            |k| std::env::var(k).ok(),
            server,
            token_file,
        ) {
            Ok(cfg) => cfg,
            Err(err) => {
                tracing::error!("{err:#}");
                return std::process::ExitCode::FAILURE;
            }
        };
        match switchyard::runner::daemon::run(cfg, shutdown()).await {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(err) => {
                tracing::error!("{err:#}");
                std::process::ExitCode::FAILURE
            }
        }
    })
}
