//! A session agent on [`LocalExecutor`] (roadmap Fáze 8): the process reads its messages from
//! stdin (`--input-format stream-json`). [`converse`] writes the first one (the job's prompt),
//! hands each `input` on, reports every turn's end and starts the idle clock at it; when the
//! clock runs out with no new message, it closes stdin and the CLI ends by itself (`idle_closed`).
//! `max_duration` and a cancel end it like any process (the group is killed).
//!
//! Session workspaces live under `{workdir}/sessions/` ([`Workspace::session`]); [`sweep`]
//! removes the expired ones — with the CLI's transcript of that workspace in the operator's
//! `SY_RUNNER_CLAUDE_CONFIG_DIR` (`projects/<the escaped path>`), which is outside it.

use std::os::unix::fs::DirBuilderExt;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use tokio::sync::mpsc;

use super::workspace::SESSIONS_DIR;
use super::{LocalExecutor, SessionIo, Workspace};
use crate::agent::runtime::AgentRuntime;
use crate::runner::protocol::TurnReport;

/// How often the daemon sweeps expired session workspaces.
pub const SWEEP_EVERY: Duration = Duration::from_secs(600);

/// A session process about to start: its first message, its channels and its idle timeout.
pub(super) struct Conversation {
    rt: Arc<dyn AgentRuntime>,
    first: String,
    io: SessionIo,
    idle: Duration,
}

impl Conversation {
    /// Without `io` (no one sends messages or reads turns) the process still gets its first
    /// message, and stdin closes after the idle timeout.
    pub(super) fn new(
        rt: Arc<dyn AgentRuntime>,
        first: String,
        io: Option<SessionIo>,
        idle_ms: u64,
    ) -> Self {
        let io = io.unwrap_or_else(|| SessionIo {
            input: mpsc::channel(1).1,
            turns: mpsc::channel(1).0,
        });
        Self {
            rt,
            first,
            io,
            idle: Duration::from_millis(idle_ms),
        }
    }

    /// The process's stdin, where the observer reports turns, and the conversation itself
    /// (`true`: it closed stdin after the idle timeout).
    pub(super) fn start(
        self,
    ) -> (
        mpsc::Receiver<String>,
        mpsc::Sender<TurnReport>,
        impl std::future::Future<Output = bool>,
    ) {
        let (stdin_tx, stdin_rx) = mpsc::channel(16);
        let (turn_tx, turn_rx) = mpsc::channel(16);
        let fut = converse(self.rt, self.first, self.io, stdin_tx, turn_rx, self.idle);
        (stdin_rx, turn_tx, fut)
    }
}

/// Drives one session process; `true` when it closed stdin after the idle timeout.
async fn converse(
    rt: Arc<dyn AgentRuntime>,
    first: String,
    mut io: SessionIo,
    stdin: mpsc::Sender<String>,
    mut turns: mpsc::Receiver<TurnReport>,
    idle: Duration,
) -> bool {
    let mut stdin = Some(stdin);
    if let Some(tx) = &stdin {
        let _ = tx.send(rt.input_line(&first)).await;
    }
    let mut idle_at: Option<tokio::time::Instant> = None;
    let mut input_open = true;
    let mut idle_closed = false;
    loop {
        let sleep = async {
            match idle_at {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            msg = io.input.recv(), if input_open => match msg {
                Some(text) => {
                    idle_at = None;
                    match &stdin {
                        Some(tx) => {
                            let _ = tx.send(rt.input_line(&text)).await;
                        }
                        None => tracing::warn!("runner: a message after the session's stdin closed"),
                    }
                }
                None => input_open = false,
            },
            report = turns.recv() => match report {
                Some(r) => {
                    let _ = io.turns.send(r).await;
                    if stdin.is_some() {
                        idle_at = Some(tokio::time::Instant::now() + idle);
                    }
                }
                // The process's stdout ended: it is over.
                None => return idle_closed,
            },
            () = sleep => {
                idle_at = None;
                // Dropping the sender ends the writer, which closes the pipe: EOF for the CLI.
                stdin = None;
                idle_closed = true;
            }
        }
    }
}

impl LocalExecutor {
    /// Removes every leftover run directory (a crash leaves them behind) — called at startup,
    /// before anything runs. The root itself is created (`0700`) if missing. Only entries named
    /// like a run id are touched: a mistyped `SY_RUNNER_WORKDIR` must not wipe a shared directory.
    pub fn clean_workdir(&self) -> std::io::Result<()> {
        let root = &self.cfg.workdir;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(root)?;
        for entry in std::fs::read_dir(root)? {
            let entry = entry?;
            let path = entry.path();
            let name = entry.file_name();
            if name == std::ffi::OsStr::new(SESSIONS_DIR) {
                // Session workspaces outlive the daemon (Fáze 8): `local_session::sweep`'s.
                continue;
            }
            let is_run = name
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
}

/// The directory name Claude Code keeps a working directory's transcripts under
/// (`projects/<name>`): every character but ASCII letters and digits becomes `-`.
pub fn project_dir_name(cwd: &Path) -> String {
    cwd.display()
        .to_string()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Removes every expired session workspace under `workdir` (and its transcript under
/// `config_dir`, when the CLI keeps them outside the workspace). Returns how many went. An entry
/// that cannot be read or removed is logged and skipped, so it never holds up the others.
pub fn sweep(workdir: &Path, config_dir: Option<&Path>, now: SystemTime) -> std::io::Result<usize> {
    let dir = workdir.join(SESSIONS_DIR);
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    let mut removed = 0;
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                tracing::warn!(dir = %dir.display(), error = %e, "runner: reading a session entry failed");
                continue;
            }
        };
        match sweep_one(&entry, config_dir, now) {
            Ok(true) => removed += 1,
            Ok(false) => {}
            Err(e) => tracing::warn!(
                path = %entry.path().display(),
                error = %e,
                "runner: sweeping a session workspace failed"
            ),
        }
    }
    Ok(removed)
}

/// Removes one expired session workspace (`true`), leaving anything else in place.
fn sweep_one(
    entry: &std::fs::DirEntry,
    config_dir: Option<&Path>,
    now: SystemTime,
) -> std::io::Result<bool> {
    let root = entry.path();
    let is_session = entry
        .file_name()
        .to_str()
        .is_some_and(|n| uuid::Uuid::parse_str(n).is_ok());
    if !is_session || !entry.file_type()?.is_dir() || !Workspace::session_expired(&root, now) {
        return Ok(false);
    }
    if let Some(config) = config_dir {
        let transcript = config
            .join("projects")
            .join(project_dir_name(&root.join("ws")));
        if transcript.is_dir() {
            std::fs::remove_dir_all(&transcript)?;
        }
    }
    std::fs::remove_dir_all(&root)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_sessions_and_their_transcripts_are_swept() {
        let base = std::env::temp_dir().join(format!("sy-sweep-{}", uuid::Uuid::new_v4()));
        let config = base.join("config");
        let (old, live) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
        let now = SystemTime::now();
        let later = now + Duration::from_secs(3600);
        drop(Workspace::session(&base, old, false, later, Duration::from_secs(1)).unwrap());
        drop(Workspace::session(&base, live, false, later, Duration::from_secs(3600)).unwrap());
        let transcript = config.join("projects").join(project_dir_name(
            &base.join(SESSIONS_DIR).join(old.to_string()).join("ws"),
        ));
        std::fs::create_dir_all(&transcript).unwrap();
        std::fs::create_dir_all(base.join(SESSIONS_DIR).join("not-a-session")).unwrap();
        let swept = sweep(&base, Some(&config), now + Duration::from_secs(60)).unwrap();
        assert_eq!(swept, 1);
        assert!(!transcript.exists());
        assert!(base.join(SESSIONS_DIR).join(live.to_string()).is_dir());
        assert!(base.join(SESSIONS_DIR).join("not-a-session").is_dir());
        assert_eq!(project_dir_name(Path::new("/a/b.c")), "-a-b-c");
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn one_unremovable_session_does_not_stop_the_sweep() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("sy-sweep-{}", uuid::Uuid::new_v4()));
        let (stuck, other) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
        let now = SystemTime::now();
        let later = now + Duration::from_secs(3600);
        for id in [stuck, other] {
            drop(Workspace::session(&base, id, false, later, Duration::from_secs(1)).unwrap());
        }
        // A read-only directory with a file in it: `remove_dir_all` fails on it (unless root).
        let locked = base
            .join(SESSIONS_DIR)
            .join(stuck.to_string())
            .join("locked");
        std::fs::create_dir_all(&locked).unwrap();
        std::fs::write(locked.join("f"), b"x").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
        let swept = sweep(&base, None, now + Duration::from_secs(60)).unwrap();
        assert!(!base.join(SESSIONS_DIR).join(other.to_string()).exists());
        let stuck_left = locked.exists();
        assert_eq!(swept, if stuck_left { 1 } else { 2 });
        if stuck_left {
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let _ = std::fs::remove_dir_all(base);
    }
}
