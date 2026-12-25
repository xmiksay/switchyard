//! Thin entry point. Everything of substance lives in the library so tests can drive it.
//!
//! `switchyard __exec …` (a command's shim, `exec::shim`) is handled before anything else: no
//! runtime, no tracing, no configuration — it applies limits and becomes the command's program.

use clap::Parser;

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
        let cli = switchyard::cli::Cli::parse();
        match switchyard::cli::run(cli).await {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(err) => {
                // `{err:#}` renders the whole anyhow context chain on one line.
                tracing::error!("{err:#}");
                std::process::ExitCode::FAILURE
            }
        }
    })
}
