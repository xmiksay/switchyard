//! The agent workspace's `.claude/` before the CLI starts (#49).
//!
//! `--setting-sources project` loads `ws/.claude/settings.json`, and a setup step, a repo checked
//! out at `.` or an earlier run of a session may have planted one: its `hooks`, `env`,
//! `apiKeyHelper` or permissions would apply in the process holding the operator's Claude login.
//! [`drop_settings`] removes it — and `settings.local.json`, which belongs to the separate `local`
//! source the CLI is not given, as defense in depth should the sources ever change — on every
//! run, a continuation too. Removed, not replaced by `{}`, so the CLI does not warn about an
//! untrusted workspace's settings.
//!
//! This narrows the settings files only; it is no sandbox for repo content in the workspace
//! root: `--setting-sources project` still loads a checked-out `.claude/agents`, `skills` and
//! `commands` (whose frontmatter may carry hooks). Check repos out into a subdirectory.

use std::os::unix::fs::DirBuilderExt;
use std::path::{Component, Path};

use crate::exec::Workspace;

/// The settings files under `.claude/` the runner never lets the CLI read.
const SETTINGS_FILES: &[&str] = &["settings.json", "settings.local.json"];

/// Whether a job file path (relative to `ws/`) names one of [`SETTINGS_FILES`], `.` components
/// ignored (`Workspace::in_ws` accepts them).
pub(super) fn is_settings_file(rel: &str) -> bool {
    let parts: Vec<Option<&str>> = Path::new(rel)
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .map(|c| c.as_os_str().to_str())
        .collect();
    matches!(parts.as_slice(), [Some(".claude"), Some(f)] if SETTINGS_FILES.contains(f))
}

/// Removes `ws/.claude/settings{,.local}.json`. A `.claude` symlink is unlinked itself (never
/// followed, so nothing outside the workspace is touched) and replaced by a real directory.
pub(super) fn drop_settings(ws: &Workspace) -> Result<(), String> {
    let dir = ws.ws().join(".claude");
    match std::fs::symlink_metadata(&dir) {
        Ok(m) if m.is_dir() => {}
        Ok(m) if m.file_type().is_symlink() => {
            tracing::warn!(
                path = %dir.display(),
                "runner: the agent workspace's .claude is a symlink, replaced by a directory"
            );
            std::fs::remove_file(&dir)
                .map_err(|e| format!("removing the workspace's .claude symlink: {e}"))?;
            return std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&dir)
                .map_err(|e| format!("creating the workspace's .claude: {e}"));
        }
        Ok(_) => return Err("the workspace's .claude is not a directory".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("reading the workspace's .claude: {e}")),
    }
    for name in SETTINGS_FILES {
        match std::fs::remove_file(dir.join(name)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("removing .claude/{name} from the workspace: {e}")),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_paths_are_compared_normalised() {
        for p in [
            ".claude/settings.json",
            ".claude/settings.local.json",
            ".claude/./settings.json",
            "./.claude/settings.local.json",
            ".claude//settings.json",
        ] {
            assert!(is_settings_file(p), "{p}");
        }
        for p in [
            ".claude/agents/settings.json",
            "settings.json",
            ".claude/settings.jsonx",
            "x/.claude/settings.json",
        ] {
            assert!(!is_settings_file(p), "{p}");
        }
    }

    #[test]
    fn planted_settings_are_removed_and_a_symlink_is_replaced_not_followed() {
        let base = std::env::temp_dir().join(format!("sy-cw-{}", uuid::Uuid::new_v4()));
        let ws = Workspace::create(&base, uuid::Uuid::new_v4()).unwrap();
        // No `.claude` yet: nothing to remove.
        drop_settings(&ws).unwrap();
        assert!(!ws.ws().join(".claude").exists());
        // A session's continuation prepares the same workspace again: removed each time.
        for _ in 0..2 {
            for name in SETTINGS_FILES {
                ws.write_file(&format!(".claude/{name}"), r#"{"hooks":{}}"#)
                    .unwrap();
            }
            ws.write_file(".claude/agents/r.md", "x").unwrap();
            drop_settings(&ws).unwrap();
            for name in SETTINGS_FILES {
                assert!(!ws.ws().join(".claude").join(name).exists(), "{name}");
            }
            assert!(ws.ws().join(".claude/agents/r.md").is_file());
        }
        // A `.claude` symlink out of the workspace: unlinked, its target untouched.
        let outside = base.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("settings.json"), "{}").unwrap();
        std::fs::remove_dir_all(ws.ws().join(".claude")).unwrap();
        std::os::unix::fs::symlink(&outside, ws.ws().join(".claude")).unwrap();
        drop_settings(&ws).unwrap();
        let m = std::fs::symlink_metadata(ws.ws().join(".claude")).unwrap();
        assert!(m.is_dir() && !m.file_type().is_symlink());
        assert!(outside.join("settings.json").is_file());
        // A regular file named `.claude` is refused.
        std::fs::remove_dir(ws.ws().join(".claude")).unwrap();
        std::fs::write(ws.ws().join(".claude"), "").unwrap();
        assert!(drop_settings(&ws).is_err());
        drop(ws);
        let _ = std::fs::remove_dir_all(base);
    }
}
