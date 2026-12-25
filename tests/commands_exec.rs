//! The local command executor (roadmap Fáze 4) against real processes — no database. What the
//! phase's "Hotovo" asks for: a timeout or a cancel kills the whole process group, output is
//! bounded and masked (not even a prefix of a secret at the cut), the environment is empty but
//! for the base and the job's own, and the capacity (`SY_RUNNER_CAPACITY`) queues, then expires.
//! Since Fáze 6 this executor is the runner daemon's.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
use nix::fcntl::{FcntlArg, FdFlag};
use switchyard::command::output;
use switchyard::command::render::shell_script;
use switchyard::exec::{
    CommandConfig, CommandExecutor, CommandJob, ExecOutcome, Finished, LocalExecutor, Placement,
};
use switchyard::model::Scope;
use switchyard::secret::Secret;
use tokio::sync::oneshot;
use uuid::Uuid;

fn workdir() -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("sy-exec-{}", Uuid::new_v4()))
}

fn executor(max_concurrent: usize) -> (Arc<LocalExecutor>, PathBuf) {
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

fn job(script: &str) -> CommandJob {
    CommandJob {
        run_id: Uuid::new_v4(),
        argv: vec!["/bin/sh".into(), "-c".into(), script.into()],
        env: BTreeMap::new(),
        max_duration: Duration::from_secs(10),
        queue_ttl: Duration::from_secs(10),
        max_output_bytes: 64 * 1024,
        mask: Default::default(),
        command: "test".into(),
        placement: Placement {
            scope: Scope::Space,
            labels: Default::default(),
        },
        lines: None,
    }
}

async fn run(exec: &LocalExecutor, job: CommandJob) -> ExecOutcome {
    let (tx, _rx) = oneshot::channel();
    exec.execute(job, tx).await
}

async fn finished(exec: &LocalExecutor, job: CommandJob) -> Finished {
    match run(exec, job).await {
        ExecOutcome::Finished(f) => f,
        other => panic!("expected a finished process, got {other:?}"),
    }
}

fn text(c: &switchyard::command::Captured) -> String {
    String::from_utf8_lossy(&c.kept).into_owned()
}

/// Whether `pid` is gone — or a zombie waiting for its (dead) parent's reaper.
fn gone(pid: i32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Err(_) => true,
        Ok(stat) => stat
            .rsplit_once(')')
            .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z')),
    }
}

async fn all_gone(pids: &[i32], within: Duration) -> bool {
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

fn pids(stdout: &str) -> Vec<i32> {
    stdout
        .split_whitespace()
        .filter_map(|p| p.parse().ok())
        .collect()
}

#[tokio::test]
async fn a_timeout_kills_the_whole_process_group() {
    let (exec, dir) = executor(4);
    let mut j = job("sleep 100 & echo $!; echo $$; sleep 100");
    j.max_duration = Duration::from_secs(1);
    let started = Instant::now();
    let f = finished(&exec, j).await;
    assert!(f.timed_out);
    assert!(started.elapsed() < Duration::from_secs(5));
    let pids = pids(&text(&f.stdout));
    assert_eq!(pids.len(), 2, "{:?}", text(&f.stdout));
    assert!(
        all_gone(&pids, Duration::from_secs(2)).await,
        "{pids:?} survived"
    );
    assert_eq!(std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0), 0);
}

#[tokio::test]
async fn a_process_ignoring_sigterm_is_killed() {
    let (exec, _) = executor(4);
    let mut j = job("trap '' TERM; echo $$; while true; do sleep 1; done");
    j.max_duration = Duration::from_millis(500);
    let f = finished(&exec, j).await;
    assert!(f.timed_out);
    assert_eq!(f.signal, Some(9), "SIGKILL after the grace period");
    assert!(all_gone(&pids(&text(&f.stdout)), Duration::from_secs(2)).await);
}

#[tokio::test]
async fn leftovers_of_an_exited_leader_are_killed() {
    let (exec, _) = executor(4);
    let f = finished(&exec, job("sleep 100 & echo $!")).await;
    assert_eq!(f.exit_code, Some(0));
    assert!(all_gone(&pids(&text(&f.stdout)), Duration::from_secs(2)).await);
}

#[tokio::test]
async fn dropping_the_future_kills_the_group_and_removes_the_workdir() {
    let (exec, dir) = executor(4);
    let j = job("sleep 100 & echo $! > pids; echo $$ >> pids; sleep 100");
    let run_dir = dir.join(j.run_id.to_string());
    let task = {
        let exec = Arc::clone(&exec);
        tokio::spawn(async move { run(&exec, j).await })
    };
    let pidfile = run_dir.join("pids");
    let until = Instant::now() + Duration::from_secs(5);
    let pids = loop {
        let found = pids(&std::fs::read_to_string(&pidfile).unwrap_or_default());
        if found.len() == 2 {
            break found;
        }
        assert!(Instant::now() < until, "the command never wrote its pids");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    task.abort();
    let _ = task.await;
    assert!(
        all_gone(&pids, Duration::from_secs(3)).await,
        "{pids:?} survived the drop"
    );
    let until = Instant::now() + Duration::from_secs(3);
    while run_dir.exists() && Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        !run_dir.exists(),
        "the run's working directory was left behind"
    );
}

#[tokio::test]
async fn output_is_bounded_and_the_pipe_drained() {
    let (exec, _) = executor(4);
    let mut j = job("head -c 10000000 /dev/zero | tr '\\0' y; echo done >&2");
    j.max_output_bytes = 1024;
    let f = finished(&exec, j).await;
    assert_eq!(
        f.exit_code,
        Some(0),
        "the process was never blocked on a full pipe"
    );
    assert_eq!(f.stdout.total, 10_000_000);
    let out = output::finish(&f.stdout, 1024, &[] as &[&str]);
    assert!(out.truncated);
    assert_eq!(out.text.len(), 1024);
    assert_eq!(text(&f.stderr), "done\n");
}

#[tokio::test]
async fn the_echo_is_on_stdout_and_masked_like_the_output() {
    let (exec, _) = executor(4);
    let secret = "tok-9f8e7d6c5b4a";
    let script = shell_script(&[
        format!("echo {secret} >/dev/null"),
        "echo \"$TOKEN\"".into(),
    ]);
    let mut j = job(&script);
    j.env.insert("TOKEN".into(), Secret::for_tests(secret));
    j.mask = ["TOKEN".to_owned()].into();
    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    j.lines = Some(tx);
    let f = finished(&exec, j).await;
    let out = output::finish(&f.stdout, 1024, &[secret]);
    assert_eq!(out.text, "$ echo *** >/dev/null\n$ echo \"$TOKEN\"\n***\n");
    assert_eq!(text(&f.stderr), "");
    let mut live = Vec::new();
    while let Ok(l) = rx.try_recv() {
        live.push(output::mask_line(&l.line, 1024, &[secret]));
    }
    assert_eq!(live, ["$ echo *** >/dev/null", "$ echo \"$TOKEN\"", "***"]);
}

#[tokio::test]
async fn a_secret_is_masked_even_across_the_cut() {
    let (exec, _) = executor(4);
    let secret = "tok-9f8e7d6c5b4a";
    for pad in [0usize, 1, 5, 1015, 1020, 1023, 1024, 1030] {
        let mut j = job(&format!(
            "head -c {pad} /dev/zero | tr '\\0' x; printf '%s' \"$TOKEN\"; printf 'err %s' \"$TOKEN\" >&2; head -c 5000 /dev/zero"
        ));
        j.max_output_bytes = 1024;
        j.env.insert("TOKEN".into(), Secret::for_tests(secret));
        j.mask = ["TOKEN".to_owned()].into();
        let f = finished(&exec, j).await;
        let out = output::finish(&f.stdout, 1024, &[secret]);
        let err = output::finish(&f.stderr, 1024, &[secret]);
        assert_eq!(err.text, "err ***");
        for n in 4..=secret.len() {
            assert!(
                !out.text.contains(&secret[..n]),
                "pad {pad}: a {n}-byte prefix of the secret leaked"
            );
        }
        if pad < 1024 {
            assert!(out.text.contains(output::MASK), "pad {pad}");
        }
    }
}

#[tokio::test]
async fn the_environment_is_empty_but_for_the_base_and_the_job() {
    let (exec, dir) = executor(4);
    let mut j = job("/usr/bin/env");
    j.env.insert("GREETING".into(), Secret::for_tests("hi"));
    let run_dir = dir.join(j.run_id.to_string());
    let f = finished(&exec, j).await;
    let vars: BTreeMap<String, String> = text(&f.stdout)
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
    let names: Vec<&str> = vars.keys().map(String::as_str).collect();
    // `sh` may add its own `PWD`/`SHLVL`/`_`; nothing of the test process (its `CARGO_*`,
    // `PATH`, `HOME`, a `SY_*` or `DATABASE_URL`) may get in.
    let shell = ["PWD", "SHLVL", "_", "OLDPWD"];
    for name in &names {
        assert!(
            ["GREETING", "HOME", "LANG", "PATH", "TMPDIR"].contains(name) || shell.contains(name),
            "unexpected variable {name}"
        );
    }
    assert_eq!(vars["PATH"], "/usr/local/bin:/usr/bin:/bin");
    assert_eq!(vars["HOME"], run_dir.display().to_string());
    assert_eq!(vars["TMPDIR"], run_dir.display().to_string());
    assert_eq!(vars["GREETING"], "hi");
}

#[tokio::test]
async fn limits_are_set() {
    let (exec, _) = executor(4);
    let f = finished(&exec, job("ulimit -c; ulimit -n")).await;
    let lines: Vec<String> = text(&f.stdout).lines().map(str::to_owned).collect();
    assert_eq!(lines, ["0", "1024"], "no core dumps, the descriptor cap");
}

/// The descriptors `ls` sees in its own process, listed without a shell in between.
async fn descriptors_of_a_command(exec: &LocalExecutor) -> Vec<String> {
    let mut j = job("");
    j.argv = vec!["/bin/ls".into(), "-1".into(), "/proc/self/fd".into()];
    let f = finished(exec, j).await;
    assert_eq!(f.exit_code, Some(0), "{}", text(&f.stderr));
    text(&f.stdout).lines().map(str::to_owned).collect()
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_command_gets_only_stdin_stdout_and_stderr() {
    let (exec, _) = executor(4);
    // 0, 1, 2 and `ls`'s own handle on the directory it lists — the lowest free number.
    assert_eq!(descriptors_of_a_command(&exec).await, ["0", "1", "2", "3"]);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_descriptor_inherited_without_cloexec_does_not_reach_the_command() {
    let (exec, _) = executor(4);
    let file = std::fs::File::open("/dev/null").unwrap();
    // `dup` never sets close-on-exec: this is what a runner or supervisor hands the server.
    let leaked = nix::unistd::dup(std::os::fd::AsRawFd::as_raw_fd(&file)).unwrap();
    let flags = nix::fcntl::fcntl(leaked, FcntlArg::F_GETFD).unwrap();
    assert!(
        !FdFlag::from_bits_truncate(flags).contains(FdFlag::FD_CLOEXEC),
        "the test's descriptor is inheritable"
    );
    let seen = descriptors_of_a_command(&exec).await;
    nix::unistd::close(leaked).unwrap();
    assert_eq!(seen, ["0", "1", "2", "3"], "descriptor {leaked} leaked");
}

#[tokio::test]
async fn the_concurrency_cap_queues_then_expires() {
    let (exec, _) = executor(1);
    let first = {
        let exec = Arc::clone(&exec);
        tokio::spawn(async move { finished(&exec, job("sleep 1")).await })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut short = job("echo never");
    short.queue_ttl = Duration::from_millis(200);
    assert!(matches!(run(&exec, short).await, ExecOutcome::Expired));
    let mut waits = job("echo ran");
    waits.queue_ttl = Duration::from_secs(5);
    let (tx, rx) = oneshot::channel();
    let second = {
        let exec = Arc::clone(&exec);
        tokio::spawn(async move { exec.execute(waits, tx).await })
    };
    rx.await.expect("the second job got its slot");
    let f = match second.await.unwrap() {
        ExecOutcome::Finished(f) => f,
        other => panic!("{other:?}"),
    };
    assert_eq!(text(&f.stdout), "ran\n");
    assert!(
        f.queued >= Duration::from_millis(500),
        "it waited for the first: {:?}",
        f.queued
    );
    assert_eq!(first.await.unwrap().exit_code, Some(0));
}

#[tokio::test]
async fn a_missing_program_fails_in_the_shim() {
    let (exec, _) = executor(4);
    let mut j = job("");
    j.argv = vec!["/nonexistent/program".into()];
    let f = finished(&exec, j).await;
    assert_eq!(f.exit_code, Some(switchyard::exec::shim::EXIT_SHIM_FAILED));
    assert!(text(&f.stderr).contains("execve"), "{}", text(&f.stderr));
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_non_dumpable_server_hides_its_environ() {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let root = status
        .lines()
        .find_map(|l| l.strip_prefix("Uid:"))
        .and_then(|ids| ids.split_whitespace().nth(1))
        == Some("0");
    if root {
        return; // root reads every /proc entry regardless.
    }
    nix::sys::prctl::set_dumpable(false).expect("set_dumpable");
    let (exec, _) = executor(4);
    let me = std::process::id();
    let f = finished(&exec, job(&format!("cat /proc/{me}/environ"))).await;
    assert_ne!(
        f.exit_code,
        Some(0),
        "a command read the server's environment"
    );
    assert!(f.stdout.kept.is_empty());
}

#[tokio::test]
async fn a_restart_removes_leftover_run_directories_only() {
    let (exec, dir) = executor(4);
    let run = dir.join(Uuid::new_v4().to_string());
    std::fs::create_dir_all(run.join("nested")).unwrap();
    std::fs::write(run.join("nested/file"), b"x").unwrap();
    std::fs::write(dir.join(Uuid::new_v4().to_string()), b"x").unwrap();
    // Not a run id: an operator's file under a mistyped SY_COMMAND_WORKDIR survives.
    std::fs::create_dir_all(dir.join("keep-me/nested")).unwrap();
    std::fs::write(dir.join("stray"), b"x").unwrap();
    exec.clean_workdir().unwrap();
    let mut left: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(left, ["keep-me", "stray"]);
    assert!(dir.join("keep-me/nested").is_dir());
}
