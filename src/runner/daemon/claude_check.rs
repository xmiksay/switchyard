//! The daemon's startup check of the agent CLI's login (#49): warnings only, never a refusal —
//! a runner that serves only commands needs no CLI, and a missing login ends an agent run
//! `runner_not_logged_in` anyway. Only the existence of files and variables is looked at; no
//! credential is ever read or logged.
//!
//! The CLI keeps its global config at `$CLAUDE_CONFIG_DIR/.claude.json` when that variable is
//! set (else `$HOME/.claude.json`) and its login at `$CLAUDE_CONFIG_DIR/.credentials.json`
//! (Linux); the runner sets `CLAUDE_CONFIG_DIR` = `SY_RUNNER_CLAUDE_CONFIG_DIR`. A `claude
//! login` run without that variable writes `$HOME/.claude.json` instead, and the CLI then warns
//! on every run that the config is missing (offering a backup from `backups/`).

use std::path::{Path, PathBuf};

use crate::agent::runtime::{ClaudeConfig, claude_code_login_vars};

/// What is wrong with the agent CLI's setup, as lines for `tracing::warn!`. `home` is the
/// daemon's `$HOME`.
pub fn warnings(cfg: &ClaudeConfig, home: Option<&Path>) -> Vec<String> {
    if !cfg.program.is_file() {
        // No CLI installed: a commands-only runner.
        return Vec::new();
    }
    let env_login = claude_code_login_vars()
        .iter()
        .any(|k| cfg.passthrough.get(*k).is_some_and(|v| !v.is_empty()));
    let home_config = home.map(|h| h.join(".claude.json")).filter(|p| p.is_file());
    let mut out = Vec::new();
    let Some(dir) = &cfg.config_dir else {
        if !env_login {
            out.push(format!(
                "agent CLI not logged in: neither SY_RUNNER_CLAUDE_CONFIG_DIR nor one of {} is \
                 set; every agent run ends runner_not_logged_in",
                claude_code_login_vars().join("/")
            ));
            if let Some(p) = home_config {
                out.push(format!(
                    "{} exists, but a run never reads the daemon's home: set \
                     SY_RUNNER_CLAUDE_CONFIG_DIR and log the CLI in again with \
                     CLAUDE_CONFIG_DIR set to it",
                    p.display()
                ));
            }
        }
        return out;
    };
    if !dir.is_dir() {
        out.push(format!(
            "SY_RUNNER_CLAUDE_CONFIG_DIR {} is not a directory: log the CLI in as this user with \
             CLAUDE_CONFIG_DIR={0} claude login",
            dir.display()
        ));
        return out;
    }
    let config = dir.join(".claude.json");
    if !config.is_file() {
        let mut line = format!(
            "agent CLI config {} is missing (the CLI warns on every run)",
            config.display()
        );
        if let Some(backup) = latest_backup(dir) {
            line.push_str(&format!(
                "; restore the latest backup: cp {} {}",
                backup.display(),
                config.display()
            ));
        }
        if let Some(p) = home_config {
            line.push_str(&format!(
                "; {} exists: the CLI was logged in without CLAUDE_CONFIG_DIR={}",
                p.display(),
                dir.display()
            ));
        }
        out.push(line);
    }
    if !env_login && !dir.join(".credentials.json").is_file() {
        out.push(format!(
            "agent CLI does not appear logged in: no {} and none of {} set; agent runs end \
             runner_not_logged_in",
            dir.join(".credentials.json").display(),
            claude_code_login_vars().join("/")
        ));
    }
    out
}

/// The newest `backups/.claude.json.backup.<timestamp>` (the CLI's millisecond timestamps sort
/// as text).
fn latest_backup(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir.join("backups"))
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(".claude.json.backup")
        })
        .map(|e| e.path())
        .max()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn scratch() -> Dir {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("sy-claude-check-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::write(dir.join("bin/claude"), "").unwrap();
        Dir(dir)
    }

    fn cfg(root: &Path, config_dir: Option<PathBuf>, login: Option<&str>) -> ClaudeConfig {
        ClaudeConfig {
            program: root.join("bin/claude"),
            server: "http://127.0.0.1:8080".parse().unwrap(),
            config_dir,
            passthrough: login
                .map(|k| BTreeMap::from([(k.to_owned(), "secret-value".to_owned())]))
                .unwrap_or_default(),
        }
    }

    #[test]
    fn no_cli_no_warning_and_a_full_login_is_quiet() {
        let d = scratch();
        let mut c = cfg(&d.0, None, None);
        c.program = d.0.join("bin/none");
        assert!(warnings(&c, None).is_empty());
        let conf = d.0.join("home/.claude");
        std::fs::create_dir_all(&conf).unwrap();
        std::fs::write(conf.join(".claude.json"), "{}").unwrap();
        std::fs::write(conf.join(".credentials.json"), "{}").unwrap();
        assert!(warnings(&cfg(&d.0, Some(conf), None), None).is_empty());
        let env = cfg(&d.0, None, Some("CLAUDE_CODE_OAUTH_TOKEN"));
        assert!(warnings(&env, None).is_empty());
    }

    #[test]
    fn no_login_at_all_is_reported_with_a_home_config_hint() {
        let d = scratch();
        let home = d.0.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join(".claude.json"), "{}").unwrap();
        let w = warnings(&cfg(&d.0, None, None), Some(&home));
        assert_eq!(w.len(), 2, "{w:?}");
        assert!(w[0].contains("runner_not_logged_in"), "{w:?}");
        assert!(w[1].contains("home/.claude.json"), "{w:?}");
        let gone = cfg(&d.0, Some(d.0.join("nope")), None);
        assert!(warnings(&gone, None)[0].contains("not a directory"));
    }

    #[test]
    fn a_missing_config_names_the_latest_backup_and_never_reads_credentials() {
        let d = scratch();
        let home = d.0.join("home");
        let conf = home.join(".claude");
        std::fs::create_dir_all(conf.join("backups")).unwrap();
        std::fs::write(home.join(".claude.json"), "{}").unwrap();
        for ts in ["1766000000000", "1767000000000"] {
            std::fs::write(conf.join(format!("backups/.claude.json.backup.{ts}")), "{}").unwrap();
        }
        let w = warnings(
            &cfg(&d.0, Some(conf.clone()), Some("ANTHROPIC_API_KEY")),
            Some(&home),
        );
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains(".claude/.claude.json is missing"), "{w:?}");
        assert!(w[0].contains("backup.1767000000000"), "{w:?}");
        assert!(w[0].contains("without CLAUDE_CONFIG_DIR"), "{w:?}");
        assert!(!w[0].contains("secret-value"));
        // Without an env login the missing credentials file is a second warning.
        std::fs::write(conf.join(".claude.json"), "{}").unwrap();
        let w = warnings(&cfg(&d.0, Some(conf), None), Some(&home));
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains(".credentials.json"), "{w:?}");
    }
}
