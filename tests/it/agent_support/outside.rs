//! A directory outside every run's workspace that a test plants symlinks to (#60), under
//! `CARGO_TARGET_TMPDIR` beside the test runners' working directories, removed on drop — a
//! failing assertion too.

use std::path::PathBuf;

use anyhow::Result;

pub struct Outside(pub PathBuf);

impl Outside {
    /// The directory, holding `agents/`, `skill/` and the file `target` ("operator's").
    pub fn new() -> Result<Self> {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("sy-outside-{}", uuid::Uuid::new_v4()));
        let me = Self(dir);
        std::fs::create_dir_all(me.0.join("agents"))?;
        std::fs::create_dir_all(me.0.join("skill"))?;
        std::fs::write(me.0.join("target"), "operator's")?;
        Ok(me)
    }

    /// Its name in `CARGO_TARGET_TMPDIR`, for a relative link to it.
    pub fn name(&self) -> String {
        self.0
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// Asserts nothing was written into it.
    pub fn untouched(&self) {
        assert_eq!(
            self.entries(),
            ["agents", "skill", "target"],
            "written outside"
        );
        assert_eq!(
            std::fs::read_to_string(self.0.join("target"))
                .ok()
                .as_deref(),
            Some("operator's")
        );
    }

    /// Every path below it, relative, sorted.
    fn entries(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut todo = vec![self.0.clone()];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    todo.push(p.clone());
                }
                if let Ok(rel) = p.strip_prefix(&self.0) {
                    out.push(rel.display().to_string());
                }
            }
        }
        out.sort();
        out
    }
}

impl Drop for Outside {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
