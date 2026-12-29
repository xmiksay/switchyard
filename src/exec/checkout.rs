//! A `checkout` setup step as one process (roadmap Fáze 7, design §4.2): `git init`, `remote add`,
//! a shallow `fetch` of one ref with every transport but `https` (and `http` to loopback) off and
//! hooks disabled, then `checkout --detach FETCH_HEAD` — a branch, a tag or a SHA alike. The URL
//! and ref reach the shell only as variables; each command is echoed (`$ git …`) to stdout like
//! a command's lines. The credential becomes an `Authorization` header in this process's
//! `GIT_CONFIG_*` environment only — never `.git/config`, never a later step or the agent.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use base64::Engine;

use crate::runner::protocol::SetupReport;

/// A ref the runner accepts: `^[A-Za-z0-9._/-]{1,255}$`, no leading `-`, no `..`.
pub fn valid_ref(r: &str) -> bool {
    (1..=255).contains(&r.len())
        && !r.starts_with('-')
        && !r.contains("..")
        && r.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-'))
}

/// `https`, or `http` to a loopback host; no userinfo, query or fragment. Returns the origin and
/// whether plain `http` must be allowed.
pub fn check_url(url: &str) -> Result<(String, bool), String> {
    let u = url::Url::parse(url).map_err(|e| format!("checkout url: {e}"))?;
    if !u.username().is_empty() || u.password().is_some() {
        return Err("checkout url must not carry credentials".into());
    }
    if u.query().is_some() || u.fragment().is_some() {
        return Err("checkout url must not have a query or fragment".into());
    }
    let http = match u.scheme() {
        "https" => false,
        "http" if crate::config::is_tls_or_loopback(url) => true,
        "http" => return Err("checkout url must be https (http only to loopback)".into()),
        other => return Err(format!("checkout url scheme {other:?} is not allowed")),
    };
    Ok((u.origin().ascii_serialization(), http))
}

/// The commit a finished checkout left in `dir`. With git's `files` ref backend `checkout
/// --detach` writes its id into `.git/HEAD`, so reading the file needs no second `git` process;
/// under `reftable` that file is only a placeholder (`ref: refs/heads/.invalid`), so `git
/// rev-parse` answers instead. `None` for anything else.
pub(super) async fn head_commit(git: &Path, dir: &Path) -> Option<String> {
    let head = std::fs::read_to_string(dir.join(".git/HEAD")).ok()?;
    let head = head.trim();
    if SetupReport::valid_commit(head) {
        return Some(head.to_owned());
    }
    rev_parse_head(git, dir).await
}

/// How long `git rev-parse HEAD` may take before the commit is left out.
const REV_PARSE_LIMIT: Duration = Duration::from_secs(10);

/// `git rev-parse HEAD` of `dir/.git` exactly — `GIT_DIR` set, so git never walks up into a
/// repository around the workspace — with no system or global config and none of the daemon's
/// environment but `PATH` (a relative `SY_RUNNER_GIT`).
async fn rev_parse_head(git: &Path, dir: &Path) -> Option<String> {
    let mut cmd = tokio::process::Command::new(git);
    cmd.env_clear();
    if let Some(path) = std::env::var_os("PATH") {
        cmd.env("PATH", path);
    }
    let run = cmd
        .args(["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
        .current_dir(dir)
        .env("GIT_DIR", dir.join(".git"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(REV_PARSE_LIMIT, run)
        .await
        .ok()?
        .ok()?;
    let sha = String::from_utf8(out.stdout).ok()?;
    let sha = sha.trim();
    (out.status.success() && SetupReport::valid_commit(sha)).then(|| sha.to_owned())
}

pub(super) struct Prepared {
    pub argv: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// Values derived from the credential that must be masked too.
    pub secrets: Vec<String>,
}

pub(super) struct Checkout<'a> {
    pub git: &'a str,
    pub url: &'a str,
    pub git_ref: &'a str,
    pub depth: Option<u32>,
    pub username: Option<&'a str>,
    pub token: Option<&'a str>,
}

/// The step's argv and environment (over `base`).
pub(super) fn prepare(c: Checkout<'_>, base: BTreeMap<String, String>) -> Result<Prepared, String> {
    let (origin, http) = check_url(c.url)?;
    if !valid_ref(c.git_ref) {
        return Err(format!("checkout ref {:?} is not allowed", c.git_ref));
    }
    let mut env = base;
    env.insert("GIT_TERMINAL_PROMPT".into(), "0".into());
    env.insert("GIT_CONFIG_NOSYSTEM".into(), "1".into());
    env.insert("SY_GIT".into(), c.git.to_owned());
    env.insert("SY_GIT_URL".into(), c.url.to_owned());
    env.insert("SY_GIT_REF".into(), c.git_ref.to_owned());
    let mut secrets = Vec::new();
    if let Some(token) = c.token.filter(|t| !t.is_empty()) {
        let user = c.username.unwrap_or("x-access-token");
        let basic = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{token}"));
        let header = format!("Authorization: Basic {basic}");
        env.insert("GIT_CONFIG_COUNT".into(), "1".into());
        env.insert(
            "GIT_CONFIG_KEY_0".into(),
            format!("http.{origin}/.extraHeader"),
        );
        env.insert("GIT_CONFIG_VALUE_0".into(), header);
        secrets.push(basic);
        secrets.push(token.to_owned());
    }
    let mut protocols = "-c protocol.allow=never -c protocol.https.allow=always".to_owned();
    if http {
        protocols.push_str(" -c protocol.http.allow=always");
    }
    let depth = c.depth.map(|d| format!(" --depth {d}")).unwrap_or_default();
    let lines = [
        ("git init -q".to_owned(), "\"$SY_GIT\" init -q".to_owned()),
        (
            format!("git remote add origin {}", c.url),
            "\"$SY_GIT\" remote add origin \"$SY_GIT_URL\"".to_owned(),
        ),
        (
            format!("git fetch --no-tags{depth} origin {}", c.git_ref),
            format!(
                "\"$SY_GIT\" {protocols} -c core.hooksPath=/dev/null fetch -q --no-tags \
                 --no-recurse-submodules{depth} origin \"$SY_GIT_REF\""
            ),
        ),
        (
            "git checkout --detach FETCH_HEAD".to_owned(),
            "\"$SY_GIT\" -c core.hooksPath=/dev/null checkout -q --detach FETCH_HEAD".to_owned(),
        ),
    ];
    let mut script = String::new();
    for (echo, run) in lines {
        script.push_str(&format!(
            "printf '%s\\n' '$ {}'\n{run}\n",
            echo.replace('\'', r"'\''")
        ));
    }
    let mut argv: Vec<String> = crate::command::render::SHELL
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    argv.push(script);
    Ok(Prepared { argv, env, secrets })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refs_and_urls_are_checked() {
        for ok in ["main", "v1.2", "feature/x-y", "0123abcd"] {
            assert!(valid_ref(ok), "{ok}");
        }
        for bad in ["", "-x", "a..b", "a b", "a;b", &"x".repeat(256)] {
            assert!(!valid_ref(bad), "{bad}");
        }
        assert_eq!(
            check_url("https://github.com/o/r.git").unwrap(),
            ("https://github.com".into(), false)
        );
        assert!(check_url("http://127.0.0.1:9/r").unwrap().1);
        assert!(check_url("http://example.com/r").is_err());
        assert!(check_url("https://u:p@h/r").is_err());
        assert!(check_url("ssh://h/r").is_err());
        assert!(check_url("file:///etc").is_err());
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        // Under `target/`, never `/tmp` (RAM on the dev machines).
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("sy-{name}-{}", uuid::Uuid::new_v4()))
    }

    #[tokio::test]
    async fn the_head_commit_is_read_only_when_detached() {
        let dir = scratch("head");
        let git = Path::new("git");
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        assert_eq!(head_commit(git, &dir).await, None, "no HEAD");
        let sha = "0123456789abcdef0123456789abcdef01234567";
        std::fs::write(dir.join(".git/HEAD"), format!("{sha}\n")).unwrap();
        assert_eq!(head_commit(git, &dir).await.as_deref(), Some(sha));
        // Not a repository: `git rev-parse` must not find the one around `target/`.
        std::fs::write(dir.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        assert_eq!(head_commit(git, &dir).await, None, "a symbolic HEAD");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// git's `reftable` backend leaves `.git/HEAD` a placeholder: `git rev-parse` reads the
    /// commit (#59). Skipped where git predates `--ref-format` (2.45).
    #[tokio::test]
    async fn the_head_commit_is_found_under_reftable() {
        let dir = scratch("reftable");
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .args(args)
                .current_dir(&dir)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .output()
                .unwrap()
        };
        if !git(&["init", "-q", "--ref-format=reftable"])
            .status
            .success()
        {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let id = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
        let commit = [&id[..], &["commit", "-q", "--allow-empty", "-m", "x"]].concat();
        assert!(git(&commit).status.success());
        assert!(git(&["checkout", "-q", "--detach"]).status.success());
        let sha = String::from_utf8(git(&["rev-parse", "HEAD"]).stdout).unwrap();
        let head = std::fs::read_to_string(dir.join(".git/HEAD")).unwrap();
        assert!(!head.contains(sha.trim()), "a placeholder HEAD: {head}");
        let found = head_commit(Path::new("git"), &dir).await;
        assert_eq!(found.as_deref(), Some(sha.trim()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_token_reaches_only_the_environment() {
        let p = prepare(
            Checkout {
                git: "/usr/bin/git",
                url: "https://h.example/r.git",
                git_ref: "main",
                depth: Some(1),
                username: Some("oauth2"),
                token: Some("tok"),
            },
            BTreeMap::new(),
        )
        .unwrap();
        assert!(!p.argv.concat().contains("tok"));
        assert_eq!(
            p.env["GIT_CONFIG_KEY_0"],
            "http.https://h.example/.extraHeader"
        );
        assert!(p.env["GIT_CONFIG_VALUE_0"].starts_with("Authorization: Basic "));
        assert_eq!(p.secrets.len(), 2);
        assert!(p.argv[3].contains("--depth 1 origin \"$SY_GIT_REF\""));
    }
}
