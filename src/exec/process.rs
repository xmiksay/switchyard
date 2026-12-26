//! One process of a job (split from `local.rs`, Fáze 7): this binary's `__exec` shim (limits,
//! `no_new_privs`, `execve` by absolute path) in a process group of its own, stdin `/dev/null` —
//! or, for a session agent (Fáze 8), a pipe fed line by line until its sender goes —
//! an environment cleared down to the given one, in the given directory. At `max_duration` the
//! group gets SIGTERM, then SIGKILL after the grace period; whatever the leader leaves behind is
//! killed when it exits; a dropped future (a cancel, the run's watchdog) does the same from
//! [`Group`]'s `Drop`. A process that leaves the group with its own `setsid` escapes this — full
//! isolation is the Kubernetes Job backend's (Fáze 9).

use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;

use super::reader::{Tap, reader};
use super::shim::Limits;
use crate::command::Captured;

/// Live process groups (killed on shutdown).
pub(super) type Live = Arc<Mutex<BTreeSet<i32>>>;

pub(super) struct Spawn<'a> {
    pub shim: &'a Path,
    pub limits: Limits,
    pub argv: &'a [String],
    pub env: &'a BTreeMap<String, String>,
    pub cwd: &'a Path,
    pub max_duration: Duration,
    pub grace: Duration,
    /// Bytes of each stream kept.
    pub keep: usize,
    pub stdout_tap: Option<Tap>,
    pub stderr_tap: Option<Tap>,
    /// Lines for stdin (each gets its newline); dropping the sender closes it. `None`: `/dev/null`.
    pub stdin: Option<mpsc::Receiver<String>>,
}

pub(super) struct Ran {
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub timed_out: bool,
    pub stdout: Captured,
    pub stderr: Captured,
}

/// Runs one process to its end; `Err` when it could not be started.
pub(super) async fn spawn(s: Spawn<'_>, live: &Live) -> Result<Ran, String> {
    let mut cmd = tokio::process::Command::new(s.shim);
    cmd.args(s.limits.to_args())
        .args(s.argv)
        .env_clear()
        .envs(s.env)
        .current_dir(s.cwd)
        .stdin(if s.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("spawning the process: {e}"))?;
    let pid = child.id().ok_or("the process has no pid")?;
    // From here on, however this future ends, the group is killed.
    let group = Group::new(pid as i32, Arc::clone(live), s.grace);
    let writer = match (s.stdin, child.stdin.take()) {
        (Some(rx), Some(pipe)) => Some(tokio::spawn(write_lines(rx, pipe))),
        _ => None,
    };
    let stdout = reader(child.stdout.take(), s.keep, s.stdout_tap);
    let stderr = reader(child.stderr.take(), s.keep, s.stderr_tap);
    let (status, timed_out) = tokio::select! {
        status = child.wait() => (status, false),
        _ = tokio::time::sleep(s.max_duration) => {
            group.signal(Signal::SIGTERM);
            let status = match tokio::time::timeout(s.grace, child.wait()).await {
                Ok(status) => status,
                Err(_) => {
                    group.signal(Signal::SIGKILL);
                    child.wait().await
                }
            };
            (status, true)
        }
    };
    group.signal(Signal::SIGKILL);
    if let Some(w) = writer {
        w.abort();
    }
    // An escaped process (its own `setsid`) may hold a pipe open: wait a grace period at most.
    let stdout = stdout.collect(s.grace).await;
    let stderr = stderr.collect(s.grace).await;
    group.finish();
    let status = status.map_err(|e| format!("waiting for the process: {e}"))?;
    Ok(Ran {
        exit_code: status.code(),
        signal: status.signal(),
        timed_out,
        stdout,
        stderr,
    })
}

/// Feeds stdin until the sender goes or the process stops reading; then the pipe closes.
async fn write_lines(mut rx: mpsc::Receiver<String>, mut pipe: tokio::process::ChildStdin) {
    while let Some(line) = rx.recv().await {
        let sent = async {
            pipe.write_all(line.as_bytes()).await?;
            pipe.write_all(b"\n").await?;
            pipe.flush().await
        };
        if sent.await.is_err() {
            return;
        }
    }
}

/// The base environment of every process: nothing of the runner's own is passed on.
pub(super) fn base_env(home: &Path) -> BTreeMap<String, String> {
    let home = home.display().to_string();
    BTreeMap::from([
        ("PATH".to_owned(), super::local::BASE_PATH.to_owned()),
        ("HOME".to_owned(), home.clone()),
        ("TMPDIR".to_owned(), home),
        ("LANG".to_owned(), "C.UTF-8".to_owned()),
    ])
}

/// A started process group: killed (SIGTERM, grace, SIGKILL) on drop unless [`Group::finish`]
/// ran — so a dropped run never leaves a process behind.
struct Group {
    pgid: i32,
    live: Live,
    grace: Duration,
    done: bool,
}

impl Group {
    fn new(pgid: i32, live: Live, grace: Duration) -> Self {
        if let Ok(mut l) = live.lock() {
            l.insert(pgid);
        }
        Self {
            pgid,
            live,
            grace,
            done: false,
        }
    }

    fn signal(&self, sig: Signal) {
        // ESRCH (nothing left in the group) is the normal case after an exit.
        let _ = killpg(Pid::from_raw(self.pgid), sig);
    }

    fn finish(mut self) {
        self.done = true;
        if let Ok(mut l) = self.live.lock() {
            l.remove(&self.pgid);
        }
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let (pgid, live, grace) = (self.pgid, Arc::clone(&self.live), self.grace);
        let _ = killpg(Pid::from_raw(pgid), Signal::SIGTERM);
        // A plain thread, not a task: this must finish even while the runtime shuts down.
        std::thread::spawn(move || {
            std::thread::sleep(grace);
            let _ = killpg(Pid::from_raw(pgid), Signal::SIGKILL);
            if let Ok(mut l) = live.lock() {
                l.remove(&pgid);
            }
        });
    }
}

/// The absolute path a program is taken from (`SY_RUNNER_GIT`, `SY_RUNNER_CLAUDE`).
pub fn absolute(path: &str, what: &str) -> anyhow::Result<PathBuf> {
    let p = PathBuf::from(path);
    if !p.is_absolute() {
        anyhow::bail!("{what} must be an absolute path");
    }
    Ok(p)
}
