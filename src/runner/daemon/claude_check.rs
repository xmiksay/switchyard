//! The daemon's startup check of the agent CLI's login (#49): warnings only, never a refusal —
//! a runner that serves only commands needs no CLI, and a missing login ends an agent run
//! `runner_not_logged_in` anyway. Only the metadata of files (and an error's kind) and the
//! presence of variables are looked at; no credential is ever read or logged.
//!
//! The CLI keeps its global config at `$CLAUDE_CONFIG_DIR/.claude.json` when that variable is
//! set (else `$HOME/.claude.json`) and its login at `$CLAUDE_CONFIG_DIR/.credentials.json`
//! (Linux); the runner sets `CLAUDE_CONFIG_DIR` = `SY_RUNNER_CLAUDE_CONFIG_DIR`. A `claude
//! login` run without that variable writes `$HOME/.claude.json` instead, and the CLI then warns
//! on every run that the config is missing (offering a backup from `backups/`).

use std::path::{Path, PathBuf};

use crate::agent::runtime::{ClaudeConfig, claude_code_login_vars};

/// What `std::fs::metadata` says about a path (`is_file`/`is_dir` would read a permission error
/// as "missing").
enum Entry {
    Missing,
    File,
    Dir,
    Other,
    /// Any error but `NotFound`; only its kind is ever shown.
    Unreadable(std::io::ErrorKind),
}

fn entry(p: &Path) -> Entry {
    match std::fs::metadata(p) {
        Ok(m) if m.is_dir() => Entry::Dir,
        Ok(m) if m.is_file() => Entry::File,
        Ok(_) => Entry::Other,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Entry::Missing,
        Err(e) => Entry::Unreadable(e.kind()),
    }
}

/// What is wrong with the agent CLI's setup, as lines for `tracing::warn!`. `home` is the
/// daemon's `$HOME`. Silent when nothing says the runner is meant to run agents (no
/// `SY_RUNNER_CLAUDE_CONFIG_DIR`, no login variable, no `$HOME/.claude.json`): a commands-only
/// runner, whether or not the CLI is installed.
pub fn warnings(cfg: &ClaudeConfig, home: Option<&Path>) -> Vec<String> {
    let env_login = claude_code_login_vars()
        .iter()
        .any(|k| cfg.passthrough.get(*k).is_some_and(|v| !v.is_empty()));
    let home_config = home
        .map(|h| h.join(".claude.json"))
        .filter(|p| matches!(entry(p), Entry::File));
    // A `claude login` without `CLAUDE_CONFIG_DIR` leaves `$HOME/.claude.json`: intent too.
    if !env_login && cfg.config_dir.is_none() && home_config.is_none() {
        return Vec::new();
    }
    let mut out = Vec::new();
    match entry(&cfg.program) {
        Entry::File => {}
        Entry::Unreadable(k) => out.push(format!(
            "SY_RUNNER_CLAUDE {} cannot be read: {k} — agent runs will fail",
            cfg.program.display()
        )),
        _ => out.push(format!(
            "SY_RUNNER_CLAUDE {} not found — agent runs will fail",
            cfg.program.display()
        )),
    }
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
    let config = dir.join(".claude.json");
    // The simplest fix when `claude login` ran without `CLAUDE_CONFIG_DIR`.
    let home_hint = home_config.map(|p| {
        format!(
            "; {} exists (the CLI was logged in without CLAUDE_CONFIG_DIR={}): copy it there — \
             cp {0} {} — or log in again with the variable set",
            p.display(),
            dir.display(),
            config.display()
        )
    });
    match entry(dir) {
        Entry::Dir => {}
        Entry::Unreadable(k) => {
            out.push(format!(
                "SY_RUNNER_CLAUDE_CONFIG_DIR {} cannot be read: {k} — it must belong to the \
                 runner's user",
                dir.display()
            ));
            return out;
        }
        _ => {
            let mut line = format!(
                "SY_RUNNER_CLAUDE_CONFIG_DIR {} is not a directory",
                dir.display()
            );
            if env_login {
                line.push_str(
                    ": create it, owned by the runner's user (the CLI keeps its config there)",
                );
            } else {
                line.push_str(&format!(
                    ": log the CLI in as this user with CLAUDE_CONFIG_DIR={} claude login; \
                     agent runs end runner_not_logged_in",
                    dir.display()
                ));
            }
            line.push_str(home_hint.as_deref().unwrap_or_default());
            out.push(line);
            // Every other check is about a file in it.
            return out;
        }
    }
    let backup = latest_backup(dir);
    // A fresh env login has no `.claude.json` yet (the CLI writes it); a backup beside a missing
    // one is the broken state the CLI warns about on every run.
    match entry(&config) {
        Entry::File => {}
        Entry::Unreadable(k) => out.push(format!(
            "agent CLI config {} cannot be read: {k}",
            config.display()
        )),
        _ if env_login && backup.is_none() => {}
        _ => {
            let mut line = format!(
                "agent CLI config {} is missing (the CLI warns on every run)",
                config.display()
            );
            if let Some(b) = &backup {
                line.push_str(&format!(
                    "; restore the latest backup: cp {} {}",
                    b.display(),
                    config.display()
                ));
            }
            line.push_str(home_hint.as_deref().unwrap_or_default());
            out.push(line);
        }
    }
    // On macOS the OAuth login lives in the Keychain, not in a file.
    let credentials = dir.join(".credentials.json");
    if cfg!(target_os = "linux") && !env_login {
        match entry(&credentials) {
            Entry::File => {}
            Entry::Unreadable(k) => out.push(format!(
                "agent CLI login {} cannot be read: {k}",
                credentials.display()
            )),
            _ => {
                let mut line = format!(
                    "agent CLI does not appear logged in: no {} and none of {} set; agent runs \
                     end runner_not_logged_in",
                    credentials.display(),
                    claude_code_login_vars().join("/")
                );
                let home_creds = home
                    .map(|h| h.join(".claude/.credentials.json"))
                    .filter(|p| matches!(entry(p), Entry::File));
                if let Some(h) = home_creds {
                    line.push_str(&format!(
                        "; {} exists: copy it there too, or log in again with CLAUDE_CONFIG_DIR={}",
                        h.display(),
                        dir.display()
                    ));
                }
                out.push(line);
            }
        }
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
    fn no_agent_intent_is_silent_and_a_full_login_is_quiet() {
        let d = scratch();
        let mut c = cfg(&d.0, None, None);
        // A commands-only runner, with the CLI installed or not.
        assert!(warnings(&c, Some(&d.0.join("home"))).is_empty());
        c.program = d.0.join("bin/none");
        assert!(warnings(&c, None).is_empty());
        let conf = d.0.join("home/.claude");
        std::fs::create_dir_all(&conf).unwrap();
        std::fs::write(conf.join(".claude.json"), "{}").unwrap();
        std::fs::write(conf.join(".credentials.json"), "{}").unwrap();
        assert!(warnings(&cfg(&d.0, Some(conf.clone()), None), None).is_empty());
        let env = cfg(&d.0, None, Some("CLAUDE_CODE_OAUTH_TOKEN"));
        assert!(warnings(&env, None).is_empty());
        // A config dir or a login variable is agent intent: a missing CLI is reported.
        for mut c in [
            cfg(&d.0, Some(conf), None),
            cfg(&d.0, None, Some("ANTHROPIC_API_KEY")),
        ] {
            c.program = d.0.join("bin/none");
            let w = warnings(&c, None);
            assert_eq!(w.len(), 1, "{w:?}");
            assert!(w[0].contains("bin/none not found"), "{w:?}");
        }
    }

    #[test]
    fn a_home_config_without_a_login_is_reported() {
        let d = scratch();
        let home = d.0.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join(".claude.json"), "{}").unwrap();
        let w = warnings(&cfg(&d.0, None, None), Some(&home));
        assert_eq!(w.len(), 2, "{w:?}");
        assert!(w[0].contains("runner_not_logged_in"), "{w:?}");
        assert!(w[1].contains("home/.claude.json"), "{w:?}");
    }

    #[test]
    fn a_missing_config_dir_advises_by_the_kind_of_login() {
        let d = scratch();
        let home = d.0.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let gone = d.0.join("nope");
        let w = warnings(&cfg(&d.0, Some(gone.clone()), None), None);
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(
            w[0].contains("not a directory") && w[0].contains("claude login"),
            "{w:?}"
        );
        let w = warnings(
            &cfg(&d.0, Some(gone.clone()), Some("ANTHROPIC_API_KEY")),
            None,
        );
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(
            w[0].contains("create it") && !w[0].contains("claude login"),
            "{w:?}"
        );
        // The home config hint is not skipped.
        std::fs::write(home.join(".claude.json"), "{}").unwrap();
        let w = warnings(&cfg(&d.0, Some(gone), None), Some(&home));
        assert!(w[0].contains("copy it there"), "{w:?}");
    }

    #[test]
    fn a_fresh_env_login_with_an_empty_config_dir_is_quiet() {
        let d = scratch();
        let conf = d.0.join("conf");
        std::fs::create_dir_all(&conf).unwrap();
        let env = cfg(&d.0, Some(conf.clone()), Some("CLAUDE_CODE_OAUTH_TOKEN"));
        assert!(warnings(&env, None).is_empty());
        // ...unless a backup says the config was lost.
        std::fs::create_dir_all(conf.join("backups")).unwrap();
        std::fs::write(conf.join("backups/.claude.json.backup.1"), "{}").unwrap();
        let w = warnings(&env, None);
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("backup.1"), "{w:?}");
    }

    #[test]
    fn a_missing_config_names_the_latest_backup_and_the_home_copy() {
        let d = scratch();
        let home = d.0.join("home");
        let conf = d.0.join("conf");
        std::fs::create_dir_all(conf.join("backups")).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join(".claude.json"), "{}").unwrap();
        for ts in ["1766000000000", "1767000000000"] {
            std::fs::write(conf.join(format!("backups/.claude.json.backup.{ts}")), "{}").unwrap();
        }
        let w = warnings(
            &cfg(&d.0, Some(conf.clone()), Some("ANTHROPIC_API_KEY")),
            Some(&home),
        );
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("conf/.claude.json is missing"), "{w:?}");
        assert!(w[0].contains("backup.1767000000000"), "{w:?}");
        let cp = format!(
            "cp {} {}",
            home.join(".claude.json").display(),
            conf.join(".claude.json").display()
        );
        assert!(w[0].contains(&cp), "{w:?}");
        assert!(!w[0].contains("secret-value"));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn without_an_env_login_a_missing_credentials_file_is_reported() {
        let d = scratch();
        let home = d.0.join("home");
        let conf = d.0.join("conf");
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::create_dir_all(&conf).unwrap();
        std::fs::write(conf.join(".claude.json"), "{}").unwrap();
        let w = warnings(&cfg(&d.0, Some(conf.clone()), None), Some(&home));
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains(".credentials.json"), "{w:?}");
        assert!(!w[0].contains("copy it there"), "{w:?}");
        std::fs::write(home.join(".claude/.credentials.json"), "{}").unwrap();
        let w = warnings(&cfg(&d.0, Some(conf), None), Some(&home));
        assert!(w[0].contains("copy it there too"), "{w:?}");
    }

    #[test]
    fn an_unreadable_config_dir_is_not_called_missing() {
        use std::os::unix::fs::PermissionsExt;
        let d = scratch();
        let locked = d.0.join("locked");
        let conf = locked.join("conf");
        std::fs::create_dir_all(&conf).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        // Root reads through any mode: nothing to test there.
        let denied = std::fs::metadata(&conf).is_err();
        let w = warnings(&cfg(&d.0, Some(conf), None), None);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
        if denied {
            assert_eq!(w.len(), 1, "{w:?}");
            assert!(
                w[0].contains("cannot be read: permission denied")
                    && !w[0].contains("not a directory"),
                "{w:?}"
            );
        }
    }
}
