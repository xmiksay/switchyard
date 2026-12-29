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
    let credentials = dir.join(".credentials.json");
    let home_creds = home
        .map(|h| h.join(".claude/.credentials.json"))
        .filter(|p| matches!(entry(p), Entry::File));
    // The simplest fix when `claude login` ran without `CLAUDE_CONFIG_DIR`.
    let home_hint = home_config.as_ref().map(|p| {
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
            // The directory must exist before anything can be copied into it.
            let mut copy = vec![format!("install -d -m 0700 {}", dir.display())];
            if let Some(p) = &home_config {
                copy.push(format!("cp {} {}", p.display(), config.display()));
            }
            if let Some(p) = home_creds.as_ref().filter(|_| !env_login) {
                copy.push(format!("cp {} {}", p.display(), credentials.display()));
            }
            if copy.len() > 1 {
                line.push_str(&format!(
                    "; the CLI was logged in without CLAUDE_CONFIG_DIR={}: copy its files there \
                     — {} — or log in again with the variable set",
                    dir.display(),
                    copy.join(" && ")
                ));
            }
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
                if let Some(h) = &home_creds {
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
#[path = "claude_check_tests.rs"]
mod tests;
