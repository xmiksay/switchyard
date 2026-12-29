//! A `checkout` setup step as one process (roadmap Fáze 7, design §4.2): `git init`, `remote add`,
//! a shallow `fetch` of one ref with every transport but `https` (and `http` to loopback) off and
//! hooks disabled, then `checkout --detach FETCH_HEAD` — a branch, a tag or a SHA alike. The URL
//! and ref reach the shell only as variables; each command is echoed (`$ git …`) to stdout like
//! a command's lines. The credential becomes an `Authorization` header in this process's
//! `GIT_CONFIG_*` environment only — never `.git/config`, never a later step or the agent.

use std::collections::BTreeMap;

use base64::Engine;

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

/// The commit a finished checkout left in `dir`: `checkout --detach` writes its id into
/// `.git/HEAD`, so reading the file needs no second `git` process. `None` for anything else.
pub(super) fn head_commit(dir: &std::path::Path) -> Option<String> {
    let head = std::fs::read_to_string(dir.join(".git/HEAD")).ok()?;
    let head = head.trim();
    crate::runner::protocol::SetupReport::valid_commit(head).then(|| head.to_owned())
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

    #[test]
    fn the_head_commit_is_read_only_when_detached() {
        // Under `target/`, never `/tmp` (RAM on the dev machines).
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("sy-head-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        assert_eq!(head_commit(&dir), None, "no HEAD");
        let sha = "0123456789abcdef0123456789abcdef01234567";
        std::fs::write(dir.join(".git/HEAD"), format!("{sha}\n")).unwrap();
        assert_eq!(head_commit(&dir).as_deref(), Some(sha));
        std::fs::write(dir.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        assert_eq!(head_commit(&dir), None, "a symbolic HEAD");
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
