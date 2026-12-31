//! [`ClaudeCode`]: the `claude` CLI as an agent (roadmap Fáze 7, 8, design §8).
//!
//! - **argv:** `SY_RUNNER_CLAUDE -p <prompt> --output-format stream-json --verbose --model …
//!   --max-budget-usd … --json-schema … --mcp-config .mcp.json --strict-mcp-config
//!   --setting-sources project --permission-mode … [--allowedTools=<rule> …]
//!   [--disallowedTools=<rule> …]`; the prompt is an argument, stdin `/dev/null`. A session
//!   (Fáze 8) has `-p --input-format stream-json` instead of the prompt (every message comes on
//!   stdin), no `--json-schema`, `--session-id <session id>` in its first run and `--resume <id>`
//!   when it continues.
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
//! - **memory** (issue #65): the run's memory in `.claude/memory/` and its index quoted in
//!   `.claude/CLAUDE.md` ([`super::claude_memory`]); the CLI's own auto-memory off both ways —
//!   `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` and `--settings {"autoMemoryEnabled":false}` — since
//!   which one a CLI version honours varies.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::json;

use super::claude_memory;
use super::claude_ws::{drop_settings, is_settings_file};
use super::passthrough::masked_values;
use super::{AgentRuntime, Observed, Prepared, Seen, stream};
use crate::exec::Workspace;
use crate::runner::protocol::{AgentJob, AgentReport};
use crate::secret::Secret;

/// `--settings`: the CLI's native auto-memory off (issue #65).
const AUTO_MEMORY_OFF: &str = r#"{"autoMemoryEnabled":false}"#;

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
            // Native auto-memory off (issue #65), beside `CLAUDE_CODE_DISABLE_AUTO_MEMORY`: flag
            // settings apply whatever `--setting-sources` names.
            "--settings".into(),
            AUTO_MEMORY_OFF.into(),
            // `project` stays: without it the CLI loads neither the workspace's `.claude/agents`,
            // `skills` nor `CLAUDE.md`. Its `settings.json` is removed first (`claude_ws`), so it
            // reads no project settings; `user` would add the config dir's `settings.json`.
            "--setting-sources".into(),
            "project".into(),
            "--permission-mode".into(),
            job.permission_mode.clone(),
        ]);
        a.extend(tool_rule_args(job));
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
                    format!("{}{ep}", crate::runner::protocol::SY_SERVER_PREFIX),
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
        let memory_dir = claude_memory::materialize(job.memory.as_ref(), ws)?;
        // Again, for a settings file a job path reached without the filter seeing it.
        drop_settings(ws)?;
        let mut env = base;
        env.extend(job.env.clone());
        env.insert("DISABLE_AUTOUPDATER".into(), "1".into());
        env.insert(
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC".into(),
            "1".into(),
        );
        env.insert("CLAUDE_CODE_DISABLE_AUTO_MEMORY".into(), "1".into());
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
            memory_dir,
        })
    }

    fn observe(&self, state: &mut Observed, raw: &str, shown: &str) -> Seen {
        stream::observe(state, raw, shown)
    }

    /// A user message of `--input-format stream-json`.
    fn input_line(&self, text: &str) -> String {
        json!({
            "type": "user",
            "message": {"role": "user", "content": [{"type": "text", "text": text}]},
        })
        .to_string()
    }

    fn report(&self, state: Observed, stderr: &str, secrets: &[String]) -> AgentReport {
        stream::report(state, stderr, secrets)
    }
}

/// One `--allowedTools=<rule>` / `--disallowedTools=<rule>` element per rule. The CLI's option
/// parser (commander) takes the text after `=` literally — a rule starting with `-` stays a
/// value, never a flag — and concatenates a repeated variadic option, while a `,` or space in a
/// rule is never a separator. The `=` form also leaves no open variadic list to swallow the
/// next argument. `agent::check` refuses a rule starting with `-` anyway.
fn tool_rule_args(job: &AgentJob) -> impl Iterator<Item = String> + '_ {
    let allowed = job
        .allowed_tools
        .iter()
        .map(|r| format!("--allowedTools={r}"));
    let denied = job
        .disallowed_tools
        .iter()
        .map(|r| format!("--disallowedTools={r}"));
    allowed.chain(denied)
}

#[cfg(test)]
#[path = "claude_code_tests.rs"]
mod tests;
