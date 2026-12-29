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
//! - **workspace:** the server-rendered `.claude/**` files and a `.mcp.json` (never written
//!   through a symlink out of the workspace — that fails the run: `exec::ws_fs`, #60) naming each endpoint
//!   as `sy-<slug>` at `<server>/mcp/<slug>` with `Authorization: Bearer ${SY_RUN_TOKEN}` — the
//!   token stays in the process environment, never on disk. No settings file: a planted one is
//!   removed before and after the job's files are written, and a server-sent one skipped
//!   ([`super::claude_ws`], #49).

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::json;

use super::claude_ws::{drop_settings, is_settings_file};
use super::passthrough::masked_values;
use super::{AgentRuntime, Observed, Prepared, Seen, stream};
use crate::exec::Workspace;
use crate::runner::protocol::{AgentJob, AgentReport};
use crate::secret::Secret;

#[derive(Debug, Clone)]
pub struct ClaudeConfig {
    /// `SY_RUNNER_CLAUDE` (absolute, default `/usr/local/bin/claude`).
    pub program: PathBuf,
    /// The server's HTTP base URL (from `SY_RUNNER_SERVER`).
    pub server: url::Url,
    /// `SY_RUNNER_CLAUDE_CONFIG_DIR`: where the operator logged the CLI in (`None`: the run's
    /// own empty `home/.claude`).
    pub config_dir: Option<PathBuf>,
    /// [`super::claude_code_passthrough`] variables of the daemon's environment — all
    /// [`Secret`]s (the derived `Debug` redacts them): the login ones are credentials, and a
    /// proxy URL may carry one.
    pub passthrough: BTreeMap<String, Secret>,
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
            // `skills` nor `CLAUDE.md`. Its `settings.json` is removed first (`claude_ws`), so it
            // reads no project settings; `user` would add the config dir's `settings.json`.
            "--setting-sources".into(),
            "project".into(),
            "--permission-mode".into(),
            job.permission_mode.clone(),
        ]);
        // One argv element per rule (the flags are variadic): a rule's own `,` or space is
        // never read as a separator. `--` or the next flag ends the list.
        for (flag, rules) in [
            ("--allowedTools", &job.allowed_tools),
            ("--disallowedTools", &job.disallowed_tools),
        ] {
            if !rules.is_empty() {
                a.push(flag.into());
                a.extend(rules.iter().cloned());
            }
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
            // A server before #49 still sends `.claude/settings.json`; its rules are the flags.
            if is_settings_file(path) {
                tracing::debug!(path = %path, "runner: agent settings file not written");
                continue;
            }
            ws.write_file(path, text)?;
        }
        ws.write_file(".mcp.json", &self.mcp_json(job))?;
        // Again, for a settings file a job path reached without the filter seeing it.
        drop_settings(ws)?;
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
            let v = v.expose_for_process();
            env.insert(k.clone(), v.to_owned());
            secrets.extend(masked_values(k, v));
        }
        Ok(Prepared {
            argv: self.argv(job),
            env,
            secrets,
        })
    }

    fn scrub(&self, line: &str, scrub: &crate::command::output::Scrub) -> String {
        super::stream_chat::scrub_line(line, scrub)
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
    use crate::exec::TestDir;

    #[test]
    fn debug_never_prints_a_passthrough_value() {
        let cfg = ClaudeConfig {
            program: "/usr/local/bin/claude".into(),
            server: "http://127.0.0.1:8080/".parse().unwrap(),
            config_dir: None,
            passthrough: BTreeMap::from([("ANTHROPIC_API_KEY".into(), Secret::for_tests("sk-x9"))]),
        };
        assert!(!format!("{cfg:?}").contains("sk-x9"));
    }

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
        let dir = TestDir::new("sy-cc");
        let ws = Workspace::create(&dir.0, uuid::Uuid::new_v4()).unwrap();
        let rt = ClaudeCode::new(ClaudeConfig {
            program: "/usr/local/bin/claude".into(),
            server: "http://127.0.0.1:8080/".parse().unwrap(),
            config_dir: None,
            passthrough: BTreeMap::from([
                ("ANTHROPIC_API_KEY".into(), Secret::for_tests("sk-x")),
                (
                    "HTTPS_PROXY".into(),
                    Secret::for_tests("http://u:px@proxy:3128"),
                ),
            ]),
        });
        let p = rt.prepare(&job(), &ws, BTreeMap::new()).unwrap();
        let mcp = std::fs::read_to_string(ws.ws().join(".mcp.json")).unwrap();
        assert!(mcp.contains("http://127.0.0.1:8080/mcp/e") && mcp.contains("${SY_RUN_TOKEN}"));
        assert!(!mcp.contains("sy_run_x"));
        assert!(ws.ws().join(".claude/agents/r.md").is_file());
        assert!(p.env["CLAUDE_CONFIG_DIR"].starts_with(&ws.home().display().to_string()));
        assert_eq!(p.secrets, ["sk-x", "http://u:px@proxy:3128"]);
        let argv = p.argv.join(" ");
        for needle in [
            "--setting-sources project",
            "--strict-mcp-config",
            "--effort high",
            "--allowedTools Read mcp__sy-e__* --disallowedTools",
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
    }

    #[test]
    fn settings_files_are_neither_kept_nor_written() {
        let dir = TestDir::new("sy-cc");
        let ws = Workspace::create(&dir.0, uuid::Uuid::new_v4()).unwrap();
        let rt = ClaudeCode::new(ClaudeConfig {
            program: "/usr/local/bin/claude".into(),
            server: "http://127.0.0.1:8080/".parse().unwrap(),
            config_dir: None,
            passthrough: BTreeMap::new(),
        });
        ws.write_file(".claude/settings.local.json", r#"{"hooks":{}}"#)
            .unwrap();
        // A server before #49 sends its settings file: skipped, the run proceeds.
        let mut sent = job();
        sent.files.insert(
            ".claude/settings.json".into(),
            r#"{"permissions":{}}"#.into(),
        );
        sent.files
            .insert(".claude/./settings.json".into(), "{}".into());
        rt.prepare(&sent, &ws, BTreeMap::new()).unwrap();
        for name in ["settings.json", "settings.local.json"] {
            assert!(!ws.ws().join(".claude").join(name).exists(), "{name}");
        }
        assert!(ws.ws().join(".claude/agents/r.md").is_file());
        let agents = ws.ws().join(".claude/agents");
        let meta = |p: &std::path::Path| std::fs::symlink_metadata(p).unwrap();
        assert!(meta(&agents).is_dir(), "a real directory");
        // A planted `.claude/agents -> .` (inside the workspace, so it is used) turns an agent
        // file into `.claude/settings.json` behind the filter's back: the removal after writing
        // catches it, and the link stays.
        std::fs::remove_dir_all(&agents).unwrap();
        std::os::unix::fs::symlink(".", &agents).unwrap();
        let mut aliased = job();
        aliased
            .files
            .insert(".claude/agents/settings.json".into(), "{}".into());
        rt.prepare(&aliased, &ws, BTreeMap::new()).unwrap();
        assert!(meta(&agents).file_type().is_symlink());
        assert!(!ws.ws().join(".claude/settings.json").exists());
    }

    #[test]
    fn a_symlink_out_of_the_workspace_fails_and_nothing_is_written() {
        let dir = TestDir::new("sy-cc");
        let outside = dir.0.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let rt = ClaudeCode::new(ClaudeConfig {
            program: "/usr/local/bin/claude".into(),
            server: "http://127.0.0.1:8080/".parse().unwrap(),
            config_dir: None,
            passthrough: BTreeMap::new(),
        });
        for link in [".claude", ".claude/agents", ".mcp.json"] {
            let ws = Workspace::create(&dir.0, uuid::Uuid::new_v4()).unwrap();
            let at = ws.ws().join(link);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(&outside, &at).unwrap();
            let e = rt.prepare(&job(), &ws, BTreeMap::new()).err().unwrap();
            assert!(
                e.contains(&format!("{link} is a symlink pointing outside")),
                "{e}"
            );
            assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "{link}");
            assert!(
                std::fs::symlink_metadata(&at)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
        }
    }
}
