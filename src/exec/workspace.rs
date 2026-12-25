//! A run's directory on the runner (roadmap Fáze 7, design §4.1), owned for the job's life and
//! removed when it goes — however the job ends:
//!
//! ```text
//! {workdir}/{run_id}/     0700
//!   ws/                   cwd of every setup step and the main process (SY_WORKSPACE)
//!   home/                 HOME and TMPDIR (no ~/.gitconfig or ~/.claude of the host)
//!   .sy/result            $SY_RESULT, .sy/state $SY_STATE (outside ws/)
//! ```

use std::os::unix::fs::DirBuilderExt;
use std::path::{Component, Path, PathBuf};

pub struct Workspace {
    root: PathBuf,
}

impl Workspace {
    /// Creates `{workdir}/{run_id}` and its subdirectories (the run's directory must not exist).
    pub fn create(workdir: &Path, run_id: uuid::Uuid) -> std::io::Result<Self> {
        let mut b = std::fs::DirBuilder::new();
        b.mode(0o700);
        b.recursive(true).create(workdir)?;
        let root = workdir.join(run_id.to_string());
        b.recursive(false).create(&root)?;
        let ws = Self { root };
        for dir in [ws.ws(), ws.home(), ws.sy()] {
            b.create(dir)?;
        }
        Ok(ws)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn ws(&self) -> PathBuf {
        self.root.join("ws")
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

    /// `ws/<rel>`, for a path the server already checked (`setup::check`); refused again here if
    /// it is absolute or climbs out.
    pub fn in_ws(&self, rel: &str) -> Result<PathBuf, String> {
        let p = Path::new(rel);
        if rel.is_empty() || rel == "." {
            return Ok(self.ws());
        }
        if p.components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
        {
            return Err(format!(
                "path {rel:?} must be relative and stay in the workspace"
            ));
        }
        Ok(self.ws().join(p))
    }

    /// Writes `ws/<rel>` (creating its directories), for an agent's rendered files.
    pub fn write_file(&self, rel: &str, text: &str) -> Result<(), String> {
        let path = self.in_ws(rel)?;
        if let Some(dir) = path.parent() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .map_err(|e| format!("creating {rel:?}: {e}"))?;
        }
        std::fs::write(&path, text).map_err(|e| format!("writing {rel:?}: {e}"))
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

impl Drop for Workspace {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.root) {
            tracing::warn!(error = %e, dir = %self.root.display(), "removing a run's directory failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layout_is_created_and_removed() {
        let base = std::env::temp_dir().join(format!("sy-ws-{}", uuid::Uuid::new_v4()));
        let id = uuid::Uuid::new_v4();
        let root;
        {
            let ws = Workspace::create(&base, id).unwrap();
            root = ws.root().to_owned();
            assert!(ws.ws().is_dir() && ws.home().is_dir());
            ws.write_file(".claude/agents/a.md", "x").unwrap();
            assert!(ws.in_ws("../x").is_err());
            assert!(ws.in_ws("/etc").is_err());
            assert_eq!(ws.in_ws("app").unwrap(), ws.ws().join("app"));
            std::fs::write(ws.result_file(), "12345").unwrap();
            let c = Workspace::read_capped(&ws.result_file(), 3).unwrap();
            assert_eq!((c.kept.as_slice(), c.total), (&b"123"[..], 5));
            assert!(Workspace::read_capped(&ws.state_file(), 3).is_none());
        }
        assert!(!root.exists());
        let _ = std::fs::remove_dir_all(base);
    }
}
