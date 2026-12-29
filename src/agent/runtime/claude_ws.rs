//! The agent workspace's `.claude/` before the CLI starts (#49).
//!
//! `--setting-sources project` loads `ws/.claude/settings.json`, and a setup step, a repo checked
//! out at `.` or an earlier run of a session may have planted one: its `hooks`, `env`,
//! `apiKeyHelper` or permissions would apply in the process holding the operator's Claude login.
//! [`drop_settings`] removes it — and `settings.local.json`, which belongs to the separate `local`
//! source the CLI is not given, as defense in depth should the sources ever change — on every
//! run, a continuation too. Removed, not replaced by `{}`, so the CLI does not warn about an
//! untrusted workspace's settings. `ClaudeCode::prepare` removes them before and again after
//! writing the job's files, so a path its filter does not recognise (a job file reaching
//! `.claude/settings.json` through a symlink inside the workspace) cannot leave one behind.
//!
//! The removal runs once per `prepare`, before the CLI starts: an agent allowed to write files
//! could still create `.claude/settings.json` during a live session, for the next run's CLI —
//! which the next `prepare` removes again. That is out of scope; this is defense in depth, not a
//! guarantee about what the agent itself does.
//!
//! This narrows the settings files only; it is no sandbox for repo content in the workspace
//! root: `--setting-sources project` still loads a checked-out `.claude/agents`, `skills` and
//! `commands` (whose frontmatter may carry hooks). Check repos out into a subdirectory.

use std::path::{Component, Path};

use crate::exec::Workspace;

/// The settings files under `.claude/` the runner never lets the CLI read.
const SETTINGS_FILES: &[&str] = &["settings.json", "settings.local.json"];

/// Whether a job file path (relative to `ws/`) names one of [`SETTINGS_FILES`], `.` components
/// ignored (`Workspace::write_file` accepts them).
pub(super) fn is_settings_file(rel: &str) -> bool {
    let parts: Vec<Option<&str>> = Path::new(rel)
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .map(|c| c.as_os_str().to_str())
        .collect();
    matches!(parts.as_slice(), [Some(".claude"), Some(f)] if SETTINGS_FILES.contains(f))
}

/// Removes `ws/.claude/settings{,.local}.json` through `Workspace::remove_files` (`exec::ws_fs`,
/// #60): a `.claude` symlink inside the workspace is followed, one out of it is an error (the run
/// fails `setup_failed`); a settings entry that is a symlink is unlinked, its target untouched; a
/// directory is removed with its contents, nothing in it followed.
pub(super) fn drop_settings(ws: &Workspace) -> Result<(), String> {
    ws.remove_files(".claude", SETTINGS_FILES)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::TestDir;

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
    fn planted_settings_are_removed_and_a_symlink_out_is_refused() {
        let dir = TestDir::new("sy-cw");
        let base = &dir.0;
        let ws = Workspace::create(base, uuid::Uuid::new_v4()).unwrap();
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
        // A `.claude` symlink out of the workspace: refused, the link and its target kept.
        let outside = base.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("settings.json"), "{}").unwrap();
        std::fs::remove_dir_all(ws.ws().join(".claude")).unwrap();
        std::os::unix::fs::symlink(&outside, ws.ws().join(".claude")).unwrap();
        let e = drop_settings(&ws).unwrap_err();
        assert!(e.contains(".claude is a symlink pointing outside"), "{e}");
        let m = std::fs::symlink_metadata(ws.ws().join(".claude")).unwrap();
        assert!(m.file_type().is_symlink());
        assert!(outside.join("settings.json").is_file());
        // A regular file named `.claude` is refused.
        std::fs::remove_file(ws.ws().join(".claude")).unwrap();
        std::fs::write(ws.ws().join(".claude"), "").unwrap();
        assert!(drop_settings(&ws).is_err());
    }
}
