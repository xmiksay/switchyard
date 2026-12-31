//! Shared helpers of the local executor's tests (`commands_exec*.rs`): an executor over a
//! fresh workdir with the built shim, a plain command job, and process checks.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use switchyard::exec::{
    CommandConfig, ExecOutcome, Finished, Job, JobExecutor, LocalExecutor, Placement,
};
use switchyard::model::Scope;
use switchyard::runner::protocol::JobMain;
use tokio::sync::oneshot;
use uuid::Uuid;

pub fn workdir() -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("sy-exec-{}", Uuid::new_v4()))
}

pub fn executor(max_concurrent: usize) -> (Arc<LocalExecutor>, PathBuf) {
    let dir = workdir();
    let cfg = CommandConfig {
        max_concurrent,
        workdir: dir.clone(),
        grace: Duration::from_millis(800),
        shim: Some(PathBuf::from(env!("CARGO_BIN_EXE_switchyard"))),
        ..CommandConfig::default()
    };
    (Arc::new(LocalExecutor::new(cfg)), dir)
}

pub fn job(script: &str) -> Job {
    Job {
        run_id: Uuid::new_v4(),
        setup: Vec::new(),
        main: JobMain::Command {
            argv: vec!["/bin/sh".into(), "-c".into(), script.into()],
            env: BTreeMap::new(),
            state_file: false,
        },
        max_duration: Duration::from_secs(10),
        queue_ttl: Duration::from_secs(10),
        max_output_bytes: 64 * 1024,
        mask: Default::default(),
        name: "test".into(),
        placement: Placement {
            scope: Scope::Space,
            labels: Default::default(),
            runner: None,
            image: None,
        },
        lines: None,
        session: None,
        setup_reports: None,
        memory: None,
    }
}

/// The main command's environment.
pub fn env(j: &mut Job) -> &mut BTreeMap<String, String> {
    match &mut j.main {
        JobMain::Command { env, .. } => env,
        JobMain::Agent(a) => &mut a.env,
    }
}

pub async fn run(exec: &LocalExecutor, job: Job) -> ExecOutcome {
    let (tx, _rx) = oneshot::channel();
    exec.execute(job, tx).await
}

pub async fn finished(exec: &LocalExecutor, job: Job) -> Finished {
    match run(exec, job).await {
        ExecOutcome::Finished(f) => f,
        other => panic!("expected a finished process, got {other:?}"),
    }
}

pub fn text(c: &switchyard::command::Captured) -> String {
    String::from_utf8_lossy(&c.kept).into_owned()
}

/// Whether `pid` is gone — or a zombie waiting for its (dead) parent's reaper.
pub fn gone(pid: i32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Err(_) => true,
        Ok(stat) => stat
            .rsplit_once(')')
            .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z')),
    }
}

pub async fn all_gone(pids: &[i32], within: Duration) -> bool {
    let until = Instant::now() + within;
    loop {
        if pids.iter().all(|p| gone(*p)) {
            return true;
        }
        if Instant::now() > until {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

pub fn pids(stdout: &str) -> Vec<i32> {
    stdout
        .split_whitespace()
        .filter_map(|p| p.parse().ok())
        .collect()
}
pub mod git;
