//! A run's directory on the runner (roadmap Fáze 7, design §4.1), owned for the job's life and
//! removed when it goes — however the job ends:
//!
//! ```text
//! {workdir}/{run_id}/     0700
//!   ws/                   cwd of every setup step and the main process (SY_WORKSPACE)
//!   home/                 HOME and TMPDIR (no ~/.gitconfig or ~/.claude of the host)
//!   .sy/result            $SY_RESULT, .sy/state $SY_STATE (outside ws/)
//! ```
//!
//! A session's directory (Fáze 8) is `{workdir}/sessions/{session_id}/` with the same layout and
//! outlives its runs: the CLI's `--resume` finds its transcript by the (stable) `ws/` path. When a
//! run ends it records `.sy/expires_at` (unix seconds; `exec::local_session` sweeps it) and the
//! `.mcp.json` goes — a continuation writes it again.

use std::collections::BTreeMap;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

pub struct Workspace {
    root: PathBuf,
    /// `root` under the work directory canonicalized when the workspace was made (`ws_fs`).
    real_root: Option<PathBuf>,
    /// A session's: kept on drop for this long.
    keep_for: Option<std::time::Duration>,
}

/// The directory of a session's workspaces.
pub const SESSIONS_DIR: &str = "sessions";

/// Why a session's workspace could not be opened.
pub const SESSION_GONE: &str = "session_workspace_gone";

impl Workspace {
    /// Creates `{workdir}/{run_id}` and its subdirectories (the run's directory must not exist).
    pub fn create(workdir: &Path, run_id: uuid::Uuid) -> std::io::Result<Self> {
        let mut b = std::fs::DirBuilder::new();
        b.mode(0o700);
        b.recursive(true).create(workdir)?;
        let root = workdir.join(run_id.to_string());
        b.recursive(false).create(&root)?;
        let ws = Self {
            root,
            real_root: real(workdir, &[&run_id.to_string()]),
            keep_for: None,
        };
        for dir in [ws.ws(), ws.home(), ws.sy()] {
            b.create(dir)?;
        }
        Ok(ws)
    }

    /// A session's workspace: created for its first run, reopened (`resume`) for a continuation
    /// — then it must exist (`Err` starts with [`SESSION_GONE`]). Until the run ends it expires
    /// no sooner than `busy_until`; afterwards `keep_for` after the end.
    pub fn session(
        workdir: &Path,
        session_id: uuid::Uuid,
        resume: bool,
        busy_until: std::time::SystemTime,
        keep_for: std::time::Duration,
    ) -> Result<Self, String> {
        let sessions = workdir.join(SESSIONS_DIR);
        let root = sessions.join(session_id.to_string());
        let mut ws = Self {
            root,
            real_root: None,
            keep_for: Some(keep_for),
        };
        let mut b = std::fs::DirBuilder::new();
        b.mode(0o700).recursive(true);
        if resume {
            if !ws.ws().is_dir() || !ws.home().is_dir() {
                return Err(format!(
                    "{SESSION_GONE}: the session's workspace is no longer on this runner"
                ));
            }
        } else {
            if ws.root.exists() {
                return Err(format!(
                    "the session's workspace {session_id} already exists"
                ));
            }
            for dir in [ws.ws(), ws.home()] {
                b.create(dir)
                    .map_err(|e| format!("creating the workspace: {e}"))?;
            }
        }
        b.create(ws.sy())
            .map_err(|e| format!("creating the workspace: {e}"))?;
        ws.real_root = real(workdir, &[SESSIONS_DIR, &session_id.to_string()]);
        ws.write_expiry(busy_until);
        Ok(ws)
    }

    fn write_expiry(&self, at: std::time::SystemTime) {
        let secs = at
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if let Err(e) = std::fs::write(self.expiry_file(), secs.to_string()) {
            tracing::warn!(error = %e, dir = %self.root.display(), "recording a session's expiry failed");
        }
    }

    pub(super) fn expiry_file(&self) -> PathBuf {
        self.sy().join("expires_at")
    }

    /// A session's workspace whose `.sy/expires_at` is past `now` (or unreadable). Running ones
    /// expire no sooner than their `max_duration` after their start.
    pub(super) fn session_expired(root: &Path, now: std::time::SystemTime) -> bool {
        let at = std::fs::read_to_string(root.join(".sy/expires_at"))
            .ok()
            .and_then(|t| t.trim().parse::<u64>().ok())
            .map(|s| std::time::UNIX_EPOCH + std::time::Duration::from_secs(s));
        at.is_none_or(|at| at <= now)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn ws(&self) -> PathBuf {
        self.root.join("ws")
    }

    fn ws_root(&self) -> super::ws_fs::WsRoot {
        super::ws_fs::WsRoot {
            path: self.ws(),
            real: self.real_root.as_ref().map(|r| r.join("ws")),
        }
    }

    pub fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn sy(&self) -> PathBuf {
        self.root.join(".sy")
    }

    pub fn result_file(&self) -> PathBuf {
        self.sy().join("result")
    }

    pub fn state_file(&self) -> PathBuf {
        self.sy().join("state")
    }

    /// Writes `ws/<rel>` as a new file (creating its directories), for an agent's rendered
    /// files: a symlink on the way is used only while it stays in `ws/`, one out of it is an
    /// error naming it (`ws_fs`, #60).
    pub fn write_file(&self, rel: &str, text: &str) -> Result<(), String> {
        super::ws_fs::write_file(&self.ws_root(), rel, text.as_bytes())
    }

    /// `ws/<rel>` as a directory inside `ws/`, made where missing, for a checkout's target; its
    /// path with every symlink resolved (`ws_fs`, #60). git gets that plain path: the check
    /// holds because nothing else runs in `ws/` between it and the step's start.
    pub fn create_dir(&self, rel: &str) -> Result<PathBuf, String> {
        super::ws_fs::create_dirs(&self.ws_root(), rel)
    }

    /// The existing directory `ws/<rel>` (a setup step's `cwd`), resolved as [`Self::create_dir`].
    pub fn dir(&self, rel: &str) -> Result<PathBuf, String> {
        super::ws_fs::existing_dir(&self.ws_root(), rel)
    }

    /// Removes each of `names` from `ws/<dir>` if there; a symlink among them is unlinked, its
    /// target untouched (`ws_fs`, #60).
    pub fn remove_files(&self, dir: &str, names: &[&str]) -> Result<(), String> {
        super::ws_fs::remove_entries(&self.ws_root(), dir, names)
    }

    /// The first `max` bytes of the regular file `ws/<rel>` and its size (`None`: none there);
    /// opened without following a link (`ws_fs`, #65).
    pub fn read_file(&self, rel: &str, max: u64) -> Result<Option<(Vec<u8>, u64)>, String> {
        super::ws_fs::read_file(&self.ws_root(), rel, max)
    }

    /// The directory `ws/<rel>` listed for an agent's memory (`None`: it does not exist): each
    /// regular file's first `max` bytes; a link or other non-file is never read (`ws_fs`, #65).
    pub fn scan_dir(
        &self,
        rel: &str,
        max: u64,
    ) -> Result<Option<BTreeMap<String, crate::agent::memory::sync::Seen>>, String> {
        super::ws_fs::scan_dir(&self.ws_root(), rel, max)
    }

    /// The first `keep` bytes of a file under `.sy/` (`None`: it does not exist).
    pub fn read_capped(path: &Path, keep: usize) -> Option<crate::command::Captured> {
        use std::io::Read;
        let file = std::fs::File::open(path).ok()?;
        let total = file.metadata().map(|m| m.len()).unwrap_or(0);
        let mut kept = Vec::new();
        let _ = file.take(keep as u64).read_to_end(&mut kept);
        Some(crate::command::Captured {
            total: total.max(kept.len() as u64),
            kept,
        })
    }
}

/// `workdir/<parts>` with the work directory (the runner's configuration, never a workspace's
/// contents) canonicalized; `None` when it cannot be.
fn real(workdir: &Path, parts: &[&str]) -> Option<PathBuf> {
    let base = workdir.canonicalize().ok()?;
    Some(parts.iter().fold(base, |p, part| p.join(part)))
}

impl Drop for Workspace {
    fn drop(&mut self) {
        if let Some(keep) = self.keep_for {
            // The token never touched the disk, but the next run writes its own `.mcp.json`.
            let _ = std::fs::remove_file(self.ws().join(".mcp.json"));
            let _ = std::fs::remove_file(self.result_file());
            self.write_expiry(std::time::SystemTime::now() + keep);
            return;
        }
        if let Err(e) = std::fs::remove_dir_all(&self.root) {
            tracing::warn!(error = %e, dir = %self.root.display(), "removing a run's directory failed");
        }
    }
}

/// A test directory under `target/` (never `/tmp`), removed on drop — a failing assertion too.
#[cfg(test)]
pub(crate) struct TestDir(pub PathBuf);

#[cfg(test)]
impl TestDir {
    pub(crate) fn new(prefix: &str) -> Self {
        Self(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join(format!("{prefix}-{}", uuid::Uuid::new_v4())),
        )
    }
}

#[cfg(test)]
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layout_is_created_and_removed() {
        let dir = TestDir::new("sy-ws");
        let base = dir.0.clone();
        let id = uuid::Uuid::new_v4();
        let root;
        {
            let ws = Workspace::create(&base, id).unwrap();
            root = ws.root().to_owned();
            assert!(ws.ws().is_dir() && ws.home().is_dir());
            ws.write_file(".claude/agents/a.md", "x").unwrap();
            assert!(ws.dir("../x").is_err());
            assert!(ws.dir("/etc").is_err());
            assert_eq!(ws.create_dir("app").unwrap(), ws.ws().join("app"));
            assert_eq!(ws.dir("app").unwrap(), ws.ws().join("app"));
            std::fs::write(ws.result_file(), "12345").unwrap();
            let c = Workspace::read_capped(&ws.result_file(), 3).unwrap();
            assert_eq!((c.kept.as_slice(), c.total), (&b"123"[..], 5));
            assert!(Workspace::read_capped(&ws.state_file(), 3).is_none());
        }
        assert!(!root.exists());
    }

    #[test]
    fn a_session_workspace_outlives_its_run() {
        use std::time::{Duration, SystemTime};
        let dir = TestDir::new("sy-ws");
        let base = dir.0.clone();
        let id = uuid::Uuid::new_v4();
        let later = SystemTime::now() + Duration::from_secs(3600);
        assert!(
            Workspace::session(&base, id, true, later, Duration::from_secs(60))
                .err()
                .is_some_and(|e| e.starts_with(SESSION_GONE)),
            "nothing to resume yet"
        );
        let root;
        {
            let ws = Workspace::session(&base, id, false, later, Duration::from_secs(60)).unwrap();
            root = ws.root().to_owned();
            ws.write_file(".mcp.json", "{}").unwrap();
            ws.write_file("notes.txt", "kept").unwrap();
            assert!(
                !Workspace::session_expired(&root, SystemTime::now()),
                "busy"
            );
        }
        assert!(root.join("ws/notes.txt").is_file(), "kept on drop");
        assert!(!root.join("ws/.mcp.json").exists(), "the MCP config goes");
        assert!(!Workspace::session_expired(&root, SystemTime::now()));
        assert!(Workspace::session_expired(
            &root,
            SystemTime::now() + Duration::from_secs(120)
        ));
        assert!(
            Workspace::session(&base, id, false, later, Duration::ZERO).is_err(),
            "taken"
        );
        let again = Workspace::session(&base, id, true, later, Duration::ZERO).unwrap();
        assert!(again.ws().join("notes.txt").is_file());
        drop(again);
    }
}
