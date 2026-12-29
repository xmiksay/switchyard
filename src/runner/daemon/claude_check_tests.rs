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
    set_mode(&dir.join("bin/claude"), 0o755);
    Dir(dir)
}

fn set_mode(p: &Path, mode: u32) {
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn cfg(root: &Path, config_dir: Option<PathBuf>, login: Option<&str>) -> ClaudeConfig {
    ClaudeConfig {
        program: root.join("bin/claude"),
        server: "http://127.0.0.1:8080".parse().unwrap(),
        config_dir,
        passthrough: login
            .map(|k| {
                BTreeMap::from([(
                    k.to_owned(),
                    crate::secret::Secret::for_tests("secret-value"),
                )])
            })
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
    // The home copies: the directory is created first, then both files are copied.
    std::fs::write(home.join(".claude.json"), "{}").unwrap();
    let w = warnings(&cfg(&d.0, Some(gone.clone()), None), Some(&home));
    let install = format!("install -d -m 0700 {} && cp", gone.display());
    assert!(w[0].contains(&install), "{w:?}");
    assert!(!w[0].contains(".credentials.json"), "{w:?}");
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    std::fs::write(home.join(".claude/.credentials.json"), "{}").unwrap();
    let w = warnings(&cfg(&d.0, Some(gone.clone()), None), Some(&home));
    for (from, to) in [
        (".claude.json", ".claude.json"),
        (".claude/.credentials.json", ".credentials.json"),
    ] {
        let cp = format!(
            "cp {} {}",
            home.join(from).display(),
            gone.join(to).display()
        );
        assert!(w[0].contains(&cp), "{w:?}");
    }
    // An env login needs no credentials file.
    let w = warnings(
        &cfg(&d.0, Some(gone), Some("ANTHROPIC_API_KEY")),
        Some(&home),
    );
    assert!(!w[0].contains(".credentials.json"), "{w:?}");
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
            w[0].contains("cannot be read: permission denied") && !w[0].contains("not a directory"),
            "{w:?}"
        );
    }
}

/// #59: a directory or a non-executable file as `SY_RUNNER_CLAUDE` is named for what it is.
#[test]
fn the_cli_path_is_named_a_directory_or_not_executable() {
    let d = scratch();
    let mut c = cfg(&d.0, None, Some("ANTHROPIC_API_KEY"));
    c.program = d.0.join("bin");
    let w = warnings(&c, None);
    assert!(w[0].contains("bin is a directory, not the CLI"), "{w:?}");
    set_mode(&d.0.join("bin/claude"), 0o644);
    let w = warnings(&cfg(&d.0, None, Some("ANTHROPIC_API_KEY")), None);
    assert!(w[0].contains("claude is not executable"), "{w:?}");
}

/// #59: a Console API-key login (`primaryApiKey` in `.claude.json`) has no `.credentials.json`
/// and is not reported as logged out — and its key never reaches a warning.
#[test]
#[cfg(target_os = "linux")]
fn an_api_key_login_in_the_config_is_not_a_missing_login() {
    let d = scratch();
    let conf = d.0.join("conf");
    std::fs::create_dir_all(&conf).unwrap();
    std::fs::write(
        conf.join(".claude.json"),
        r#"{"primaryApiKey": "sk-ant-key"}"#,
    )
    .unwrap();
    assert!(warnings(&cfg(&d.0, Some(conf.clone()), None), None).is_empty());
    std::fs::write(conf.join(".claude.json"), r#"{"primaryApiKey": ""}"#).unwrap();
    let w = warnings(&cfg(&d.0, Some(conf), None), None);
    assert!(
        w[0].contains(".credentials.json") && !w[0].contains("sk-ant"),
        "{w:?}"
    );
}

/// #59: the newest backup by its timestamp as a number, not as text.
#[test]
fn the_latest_backup_is_the_newest_timestamp() {
    let d = scratch();
    let conf = d.0.join("conf");
    std::fs::create_dir_all(conf.join("backups")).unwrap();
    for ts in ["999", "1000", "200"] {
        std::fs::write(conf.join(format!("backups/.claude.json.backup.{ts}")), "{}").unwrap();
    }
    std::fs::write(conf.join("backups/unrelated"), "{}").unwrap();
    let latest = latest_backup(&conf).unwrap();
    assert!(latest.ends_with(".claude.json.backup.1000"), "{latest:?}");
}
