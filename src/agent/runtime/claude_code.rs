//! [`ClaudeCode`]: the `claude` CLI as an agent (roadmap Fáze 7, 8, design §8).
//!
//! - **argv:** `SY_RUNNER_CLAUDE -p <prompt> --output-format stream-json --verbose --model …
//!   --max-budget-usd … --json-schema … --mcp-config .mcp.json --strict-mcp-config
//!   --setting-sources project --permission-mode … [--allowedTools …] [--disallowedTools …]`;
//!   the prompt is an argument, stdin `/dev/null`. A session (Fáze 8) has `-p --input-format
//!   stream-json` instead of the prompt (every message comes on stdin), no `--json-schema`,
//!   `--session-id <session id>` in its first run and `--resume <id>` when it continues.
//! - **env:** the runner's minimal base (`HOME` = the run's own `home/`), the job's `SY_*`, no
//!   autoupdater or nonessential traffic, `CLAUDE_CONFIG_DIR` = `SY_RUNNER_CLAUDE_CONFIG_DIR` or
//!   `home/.claude` — so the host's `~/.claude` is never read — and an allowlist of the
//!   daemon's own variables (its operator's login: Rozhodnutí 7/Q2, switchyard holds no Claude
//!   credential), masked in every output.
//! - **workspace:** the server-rendered `.claude/**` files and a `.mcp.json` naming each endpoint
//!   as `sy-<slug>` at `<server>/mcp/<slug>` with `Authorization: Bearer ${SY_RUN_TOKEN}` — the
//!   token stays in the process environment, never on disk. Any `.claude/settings.json` /
//!   `settings.local.json` (planted by setup, the repo or an earlier session run) is removed
//!   first, on every run including a continuation (#49).

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::json;

use super::{AgentRuntime, Observed, Prepared, Seen, stream};
use crate::exec::Workspace;
use crate::runner::protocol::{AgentJob, AgentReport};

/// The daemon's own variables an agent's CLI receives (its operator's login and proxy).
pub const PASSTHROUGH: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "NO_PROXY",
];

/// Of [`PASSTHROUGH`], the ones that are credentials.
pub(super) const SECRET_PASSTHROUGH: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
];

#[derive(Debug, Clone)]
pub struct ClaudeConfig {
    /// `SY_RUNNER_CLAUDE` (absolute, default `/usr/local/bin/claude`).
    pub program: PathBuf,
    /// The server's HTTP base URL (from `SY_RUNNER_SERVER`).
    pub server: url::Url,
    /// `SY_RUNNER_CLAUDE_CONFIG_DIR`: where the operator logged the CLI in (`None`: the run's
    /// own empty `home/.claude`).
    pub config_dir: Option<PathBuf>,
    /// [`PASSTHROUGH`] variables of the daemon's environment.
    pub passthrough: BTreeMap<String, String>,
}

pub struct ClaudeCode {
    cfg: ClaudeConfig,
}

impl ClaudeCode {
    pub fn new(cfg: ClaudeConfig) -> Self {
        Self { cfg }
    }

    fn argv(&self, job: &AgentJob) -> Vec<String> {
        let mut a = vec![self.cfg.program.display().to_string(), "-p".into()];
        // A session: every message, the first too, comes on stdin. A oneshot's prompt is the
        // last argument, after `--` (below).
        if job.session.is_some() {
            a.extend(["--input-format".into(), "stream-json".into()]);
        }
        a.extend([
            "--output-format".into(),
            "stream-json".into(),
            "--verbose".into(),
            "--model".into(),
            job.model.clone(),
        ]);
        if let Some(e) = &job.effort {
            a.extend(["--effort".into(), e.clone()]);
        }
        a.extend(["--max-budget-usd".into(), job.max_budget_usd.clone()]);
        if let Some(s) = &job.system_prompt {
            a.extend(["--append-system-prompt".into(), s.clone()]);
        }
        // A session's result is fixed by the server (Rozhodnutí 8/Q2): no schema for the CLI.
        if job.session.is_none() {
            a.extend(["--json-schema".into(), job.output_schema.to_string()]);
        }
        // A session's first run names the CLI's session after it, so a continuation finds it
        // even when no turn ended; a continuation resumes it.
        if let Some(s) = &job.session {
            match &s.resume {
                Some(id) => a.extend(["--resume".into(), id.clone()]),
                None => a.extend(["--session-id".into(), s.session_id.to_string()]),
            }
        }
        a.extend([
            "--mcp-config".into(),
            ".mcp.json".into(),
            "--strict-mcp-config".into(),
            // `project` stays: without it the CLI loads neither the workspace's `.claude/agents`,
            // `skills` nor `CLAUDE.md`. Its settings files are removed first (`prepare`), so it
            // reads no project settings; `user` would add the config dir's `settings.json`.
            "--setting-sources".into(),
            "project".into(),
            "--permission-mode".into(),
            job.permission_mode.clone(),
        ]);
        if !job.allowed_tools.is_empty() {
            a.extend(["--allowedTools".into(), job.allowed_tools.join(",")]);
        }
        if !job.disallowed_tools.is_empty() {
            a.extend(["--disallowedTools".into(), job.disallowed_tools.join(",")]);
        }
        // Oneshot: the prompt, stdin `/dev/null`. After `--`, so a rendered prompt starting
        // with `-` (a caller's `{{param}}`) can never be read as an option.
        if job.session.is_none() {
            a.extend(["--".into(), job.prompt.clone()]);
        }
        a
    }

    fn mcp_json(&self, job: &AgentJob) -> String {
        let base = self.cfg.server.as_str().trim_end_matches('/');
        let servers: serde_json::Map<String, serde_json::Value> = job
            .mcp
            .iter()
            .map(|ep| {
                (
                    format!("sy-{ep}"),
                    json!({
                        "type": "http",
                        "url": format!("{base}/mcp/{ep}"),
                        "headers": {"Authorization": "Bearer ${SY_RUN_TOKEN}"},
                    }),
                )
            })
            .collect();
        json!({ "mcpServers": servers }).to_string()
    }
}

/// The project settings files the CLI would load with `--setting-sources project`.
const SETTINGS_FILES: &[&str] = &["settings.json", "settings.local.json"];

/// Removes `ws/.claude/settings{,.local}.json` before the CLI starts (#49): a setup step, the
/// checked-out repo or an earlier run of a session may have planted one, and its `hooks`, `env`
/// or `apiKeyHelper` would run in the process holding the operator's Claude login. Removed, not
/// replaced by `{}`, so the CLI does not warn about an untrusted workspace's settings. A
/// `.claude` that is not a real directory (a symlink) is refused: removing through it could hit
/// a file outside the workspace.
fn drop_settings(ws: &Workspace) -> Result<(), String> {
    let dir = ws.ws().join(".claude");
    match std::fs::symlink_metadata(&dir) {
        Ok(m) if m.is_dir() => {}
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

impl AgentRuntime for ClaudeCode {
    fn prepare(
        &self,
        job: &AgentJob,
        ws: &Workspace,
        base: BTreeMap<String, String>,
    ) -> Result<Prepared, String> {
        if job.runtime != "claude_code" {
            return Err(format!("unsupported agent runtime {:?}", job.runtime));
        }
        drop_settings(ws)?;
        for (path, text) in &job.files {
            if !path.starts_with(".claude/") {
                return Err(format!("agent file {path:?} must be under .claude/"));
            }
            if SETTINGS_FILES
                .iter()
                .any(|n| path == &format!(".claude/{n}"))
            {
                return Err(format!("agent file {path:?}: no settings file is written"));
            }
            ws.write_file(path, text)?;
        }
        ws.write_file(".mcp.json", &self.mcp_json(job))?;
        let mut env = base;
        env.extend(job.env.clone());
        env.insert("DISABLE_AUTOUPDATER".into(), "1".into());
        env.insert(
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC".into(),
            "1".into(),
        );
        env.insert("SY_WORKSPACE".into(), ws.ws().display().to_string());
        let config_dir = match &self.cfg.config_dir {
            Some(dir) => dir.clone(),
            None => ws.home().join(".claude"),
        };
        env.insert("CLAUDE_CONFIG_DIR".into(), config_dir.display().to_string());
        let mut secrets = Vec::new();
        for (k, v) in &self.cfg.passthrough {
            env.insert(k.clone(), v.clone());
            if SECRET_PASSTHROUGH.contains(&k.as_str()) && !v.is_empty() {
                secrets.push(v.clone());
            }
        }
        Ok(Prepared {
            argv: self.argv(job),
            env,
            secrets,
        })
    }

    fn observe(&self, state: &mut Observed, line: &str) -> Seen {
        stream::observe(state, line)
    }

    /// A user message of `--input-format stream-json`.
    fn input_line(&self, text: &str) -> String {
        json!({
            "type": "user",
            "message": {"role": "user", "content": [{"type": "text", "text": text}]},
        })
        .to_string()
    }

    fn report(&self, state: Observed, stderr: &str) -> AgentReport {
        stream::report(state, stderr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job() -> AgentJob {
        AgentJob {
            runtime: "claude_code".into(),
            prompt: "do it".into(),
            model: "claude-x".into(),
            effort: Some("high".into()),
            max_budget_usd: "2.5".into(),
            system_prompt: None,
            output_schema: json!({"type": "object"}),
            allowed_tools: vec!["Read".into(), "mcp__sy-e__*".into()],
            disallowed_tools: vec!["AskUserQuestion".into()],
            permission_mode: "default".into(),
            files: BTreeMap::from([(".claude/agents/r.md".into(), "x".into())]),
            mcp: vec!["e".into()],
            env: BTreeMap::from([("SY_RUN_TOKEN".into(), "sy_run_x".into())]),
            session: None,
        }
    }

    #[test]
    fn the_workspace_and_argv_are_prepared_without_the_token_on_disk() {
        let base = std::env::temp_dir().join(format!("sy-cc-{}", uuid::Uuid::new_v4()));
        let ws = Workspace::create(&base, uuid::Uuid::new_v4()).unwrap();
        let rt = ClaudeCode::new(ClaudeConfig {
            program: "/usr/local/bin/claude".into(),
            server: "http://127.0.0.1:8080/".parse().unwrap(),
            config_dir: None,
            passthrough: BTreeMap::from([("ANTHROPIC_API_KEY".into(), "sk-x".into())]),
        });
        let p = rt.prepare(&job(), &ws, BTreeMap::new()).unwrap();
        let mcp = std::fs::read_to_string(ws.ws().join(".mcp.json")).unwrap();
        assert!(mcp.contains("http://127.0.0.1:8080/mcp/e") && mcp.contains("${SY_RUN_TOKEN}"));
        assert!(!mcp.contains("sy_run_x"));
        assert!(ws.ws().join(".claude/agents/r.md").is_file());
        assert!(p.env["CLAUDE_CONFIG_DIR"].starts_with(&ws.home().display().to_string()));
        assert_eq!(p.secrets, vec!["sk-x".to_owned()]);
        let argv = p.argv.join(" ");
        for needle in [
            "--setting-sources project",
            "--strict-mcp-config",
            "--effort high",
            "--allowedTools Read,mcp__sy-e__*",
            "--disallowedTools AskUserQuestion",
            "--permission-mode default",
            "--max-budget-usd 2.5",
        ] {
            assert!(argv.contains(needle), "{needle}");
        }
        assert!(argv.contains("--json-schema") && argv.ends_with(" -- do it"));
        let mut dashed = job();
        dashed.prompt = "--dangerously-skip-permissions".into();
        let argv = rt.prepare(&dashed, &ws, BTreeMap::new()).unwrap().argv;
        assert_eq!(
            argv[argv.len() - 2..],
            ["--", "--dangerously-skip-permissions"]
        );
        let mut session = job();
        session.session = Some(crate::runner::protocol::SessionJob {
            session_id: uuid::Uuid::new_v4(),
            idle_timeout_ms: 1000,
            workspace_ttl_ms: 1000,
            resume: Some("sess-1".into()),
        });
        let argv = rt
            .prepare(&session, &ws, BTreeMap::new())
            .unwrap()
            .argv
            .join(" ");
        assert!(argv.contains("-p --input-format stream-json --output-format stream-json"));
        assert!(argv.contains("--resume sess-1") && !argv.contains("--session-id"));
        if let Some(s) = session.session.as_mut() {
            s.resume = None;
        }
        let first = rt
            .prepare(&session, &ws, BTreeMap::new())
            .unwrap()
            .argv
            .join(" ");
        assert!(first.contains("--session-id") && !first.contains("--resume"));
        assert!(!argv.contains("--json-schema") && !argv.contains("do it"));
        let line: serde_json::Value = serde_json::from_str(&rt.input_line("hi")).unwrap();
        assert_eq!(
            line,
            json!({"type": "user", "message": {"role": "user", "content": [{"type": "text", "text": "hi"}]}})
        );
        let mut bad = job();
        bad.files.insert("../x".into(), "y".into());
        assert!(rt.prepare(&bad, &ws, BTreeMap::new()).is_err());
        drop(ws);
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn planted_project_settings_are_gone_before_the_cli_starts() {
        let base = std::env::temp_dir().join(format!("sy-cc-{}", uuid::Uuid::new_v4()));
        let ws = Workspace::create(&base, uuid::Uuid::new_v4()).unwrap();
        let rt = ClaudeCode::new(ClaudeConfig {
            program: "/usr/local/bin/claude".into(),
            server: "http://127.0.0.1:8080/".parse().unwrap(),
            config_dir: None,
            passthrough: BTreeMap::new(),
        });
        // No `.claude` yet: nothing to remove.
        let mut bare = job();
        bare.files.clear();
        rt.prepare(&bare, &ws, BTreeMap::new()).unwrap();
        for name in SETTINGS_FILES {
            ws.write_file(&format!(".claude/{name}"), r#"{"hooks":{}}"#)
                .unwrap();
        }
        // A session's continuation prepares the same workspace again: removed each time.
        for _ in 0..2 {
            rt.prepare(&job(), &ws, BTreeMap::new()).unwrap();
            for name in SETTINGS_FILES {
                assert!(!ws.ws().join(".claude").join(name).exists(), "{name}");
            }
            assert!(ws.ws().join(".claude/agents/r.md").is_file());
            ws.write_file(".claude/settings.json", "{}").unwrap();
        }
        let mut sent = job();
        sent.files
            .insert(".claude/settings.local.json".into(), "{}".into());
        assert!(rt.prepare(&sent, &ws, BTreeMap::new()).is_err());
        // A `.claude` symlink (out of the workspace) is refused, its target untouched.
        let outside = base.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("settings.json"), "{}").unwrap();
        std::fs::remove_dir_all(ws.ws().join(".claude")).unwrap();
        std::os::unix::fs::symlink(&outside, ws.ws().join(".claude")).unwrap();
        assert!(rt.prepare(&job(), &ws, BTreeMap::new()).is_err());
        assert!(outside.join("settings.json").is_file());
        drop(ws);
        let _ = std::fs::remove_dir_all(base);
    }
}
