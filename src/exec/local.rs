//! [`LocalExecutor`]: commands as processes of this server (roadmap Fáze 4, T3).
//!
//! - **Queue:** a FIFO semaphore of `SY_MAX_COMMANDS` slots; a job waits at most its
//!   `queue_ttl`, then it is `Expired` without spawning anything.
//! - **Process:** this binary's `__exec` shim (limits, `no_new_privs`, `execve` by absolute path),
//!   in a process group of its own, stdin `/dev/null`, an environment cleared down to `PATH`,
//!   `HOME`, `TMPDIR`, `LANG` plus the job's own, working directory `{workdir}/{run_id}` (`0700`).
//! - **End:** at `max_duration` the group gets SIGTERM, then SIGKILL after the grace period;
//!   whatever the leader leaves behind is killed when it exits; a dropped future (a cancel, the
//!   run's watchdog) does the same from [`Group`]'s `Drop`. A process that leaves the group with
//!   its own `setsid` escapes this — full isolation is the Kubernetes Job backend's (Fáze 9).
//! - **Output:** two readers keep the first `job.keep_bytes()` of each stream and drain the rest,
//!   so a chatty process never blocks on a full pipe.

use std::collections::BTreeSet;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use tokio::io::AsyncReadExt;
use tokio::sync::{Semaphore, oneshot};

use crate::command::Captured;

use super::shim::Limits;
use super::{CommandConfig, CommandExecutor, CommandJob, ExecOutcome, Finished};

/// The environment every process starts from; nothing of the server's own is passed on.
const BASE_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

pub struct LocalExecutor {
    shim: PathBuf,
    cfg: CommandConfig,
    slots: Arc<Semaphore>,
    /// Process groups alive right now (killed on shutdown).
    live: Arc<Mutex<BTreeSet<i32>>>,
}

impl LocalExecutor {
    pub fn new(cfg: CommandConfig) -> Self {
        let shim = cfg
            .shim
            .clone()
            .or_else(|| std::env::current_exe().ok())
            .unwrap_or_else(|| PathBuf::from("/proc/self/exe"));
        Self {
            shim,
            slots: Arc::new(Semaphore::new(cfg.max_concurrent)),
            cfg,
            live: Arc::default(),
        }
    }

    /// Removes every leftover run directory (a crash leaves them behind) — called at startup,
    /// before anything runs. The root itself is created (`0700`) if missing. Only entries named
    /// like a run id are touched: a mistyped `SY_COMMAND_WORKDIR` must not wipe a shared directory.
    pub fn clean_workdir(&self) -> std::io::Result<()> {
        let root = &self.cfg.workdir;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(root)?;
        for entry in std::fs::read_dir(root)? {
            let entry = entry?;
            let path = entry.path();
            let is_run = entry
                .file_name()
                .to_str()
                .is_some_and(|n| uuid::Uuid::parse_str(n).is_ok());
            if !is_run {
                tracing::warn!(path = %path.display(), "not a run directory; left in place");
                continue;
            }
            if entry.file_type()?.is_dir() {
                std::fs::remove_dir_all(&path)?;
            } else {
                std::fs::remove_file(&path)?;
            }
        }
        Ok(())
    }

    fn limits(&self, job: &CommandJob) -> Limits {
        Limits {
            nofile: 1024,
            fsize: self.cfg.max_file_bytes,
            address_space: self.cfg.memory_bytes,
            // A backstop under the wall clock, which is what normally ends a busy process.
            cpu_seconds: job.max_duration.as_secs() + 5,
        }
    }

    async fn run(&self, job: CommandJob, queued: Duration) -> ExecOutcome {
        let dir = self.cfg.workdir.join(job.run_id.to_string());
        if let Err(e) = make_dir(&self.cfg.workdir, &dir) {
            return ExecOutcome::SpawnFailed(format!("creating the working directory: {e}"));
        }
        let mut cmd = tokio::process::Command::new(&self.shim);
        cmd.args(self.limits(&job).to_args())
            .args(&job.argv)
            .env_clear()
            .env("PATH", BASE_PATH)
            .env("HOME", &dir)
            .env("TMPDIR", &dir)
            .env("LANG", "C.UTF-8");
        for (name, value) in &job.env {
            cmd.env(name, value.expose_for_process());
        }
        cmd.current_dir(&dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true);
        let start = Instant::now();
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                return ExecOutcome::SpawnFailed(format!("spawning the process: {e}"));
            }
        };
        let Some(pid) = child.id() else {
            let _ = std::fs::remove_dir_all(&dir);
            return ExecOutcome::SpawnFailed("the process has no pid".to_owned());
        };
        // From here on, however this future ends, the group is killed and the directory removed.
        let group = Group::new(pid as i32, dir, Arc::clone(&self.live), self.cfg.grace);
        let keep = job.keep_bytes();
        let stdout = reader(child.stdout.take(), keep);
        let stderr = reader(child.stderr.take(), keep);

        let (status, timed_out) = tokio::select! {
            status = child.wait() => (status, false),
            _ = tokio::time::sleep(job.max_duration) => {
                group.signal(Signal::SIGTERM);
                let status = match tokio::time::timeout(self.cfg.grace, child.wait()).await {
                    Ok(status) => status,
                    Err(_) => {
                        group.signal(Signal::SIGKILL);
                        child.wait().await
                    }
                };
                (status, true)
            }
        };
        // Whatever the leader left running in its group goes with it.
        group.signal(Signal::SIGKILL);
        let duration = start.elapsed();
        // An escaped process (its own `setsid`) may hold a pipe open: wait a grace period at most.
        let stdout = stdout.collect(self.cfg.grace).await;
        let stderr = stderr.collect(self.cfg.grace).await;
        group.finish();
        match status {
            Ok(status) => ExecOutcome::Finished(Finished {
                exit_code: status.code(),
                signal: status.signal(),
                timed_out,
                stdout,
                stderr,
                duration,
                queued,
            }),
            Err(e) => ExecOutcome::SpawnFailed(format!("waiting for the process: {e}")),
        }
    }
}

#[async_trait::async_trait]
impl CommandExecutor for LocalExecutor {
    async fn execute(&self, job: CommandJob, started: oneshot::Sender<()>) -> ExecOutcome {
        let waiting = Instant::now();
        let permit = match tokio::time::timeout(
            job.queue_ttl,
            Arc::clone(&self.slots).acquire_owned(),
        )
        .await
        {
            Err(_) => return ExecOutcome::Expired,
            Ok(Err(_)) => return ExecOutcome::SpawnFailed("the executor is shut down".to_owned()),
            Ok(Ok(permit)) => permit,
        };
        let queued = waiting.elapsed();
        let _ = started.send(());
        let outcome = self.run(job, queued).await;
        drop(permit);
        outcome
    }

    async fn shutdown(&self) {
        self.slots.close();
        let groups: Vec<i32> = self
            .live
            .lock()
            .map(|g| g.iter().copied().collect())
            .unwrap_or_default();
        for pgid in &groups {
            let _ = killpg(Pid::from_raw(*pgid), Signal::SIGTERM);
        }
        if !groups.is_empty() {
            tokio::time::sleep(self.cfg.grace).await;
        }
        for pgid in groups {
            let _ = killpg(Pid::from_raw(pgid), Signal::SIGKILL);
        }
    }
}

fn make_dir(root: &Path, dir: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.mode(0o700);
    b.recursive(true).create(root)?;
    b.recursive(false).create(dir)
}

/// A started process group and its working directory: killed (SIGTERM, grace, SIGKILL) and
/// removed on drop unless [`Group::finish`] ran — so a dropped run never leaves a process behind.
struct Group {
    pgid: i32,
    dir: PathBuf,
    live: Arc<Mutex<BTreeSet<i32>>>,
    grace: Duration,
    done: bool,
}

impl Group {
    fn new(pgid: i32, dir: PathBuf, live: Arc<Mutex<BTreeSet<i32>>>, grace: Duration) -> Self {
        if let Ok(mut l) = live.lock() {
            l.insert(pgid);
        }
        Self {
            pgid,
            dir,
            live,
            grace,
            done: false,
        }
    }

    fn signal(&self, sig: Signal) {
        // ESRCH (nothing left in the group) is the normal case after an exit.
        let _ = killpg(Pid::from_raw(self.pgid), sig);
    }

    /// The process exited and its group was killed: only the directory is left to remove.
    fn finish(mut self) {
        self.done = true;
        if let Ok(mut l) = self.live.lock() {
            l.remove(&self.pgid);
        }
        if let Err(e) = std::fs::remove_dir_all(&self.dir) {
            tracing::warn!(error = %e, dir = %self.dir.display(), "removing a command's working directory failed");
        }
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let (pgid, dir, live, grace) = (
            self.pgid,
            self.dir.clone(),
            Arc::clone(&self.live),
            self.grace,
        );
        let _ = killpg(Pid::from_raw(pgid), Signal::SIGTERM);
        // A plain thread, not a task: this must finish even while the runtime shuts down.
        std::thread::spawn(move || {
            std::thread::sleep(grace);
            let _ = killpg(Pid::from_raw(pgid), Signal::SIGKILL);
            if let Ok(mut l) = live.lock() {
                l.remove(&pgid);
            }
            let _ = std::fs::remove_dir_all(&dir);
        });
    }
}

/// One stream being read into a bounded buffer.
struct Reader {
    buf: Arc<Mutex<Captured>>,
    task: tokio::task::JoinHandle<()>,
}

fn reader<R>(stream: Option<R>, keep: usize) -> Reader
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    let buf = Arc::new(Mutex::new(Captured::default()));
    let sink = Arc::clone(&buf);
    let task = tokio::spawn(async move {
        let Some(mut stream) = stream else { return };
        let mut chunk = vec![0u8; 16 * 1024];
        loop {
            match stream.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if let Ok(mut b) = sink.lock() {
                        b.push(&chunk[..n], keep);
                    }
                }
            }
        }
    });
    Reader { buf, task }
}

impl Reader {
    /// What was read by EOF, or by `wait` if the stream stays open.
    async fn collect(self, wait: Duration) -> Captured {
        let Reader { buf, mut task } = self;
        if tokio::time::timeout(wait, &mut task).await.is_err() {
            task.abort();
        }
        buf.lock().map(|b| b.clone()).unwrap_or_default()
    }
}
