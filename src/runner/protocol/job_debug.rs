//! Hand-written `Debug` for the job types whose `env` holds credentials (a run token, a
//! checkout token, scope variables): each value prints as `***`, only its name shows (#72).
//! Only `env` values are redacted — everything else prints as it is (argv, a checkout URL, the
//! MCP config's names), so never log a job for anything more than its shape. An agent's prompt
//! and system prompt (rendered from params) print as their length only, a file as its name.

use std::collections::BTreeMap;
use std::fmt;

use super::{AgentJob, JobMain, SetupStep};

/// A text shown as its length only.
struct Length<'a>(&'a str);

impl fmt::Debug for Length<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<{} bytes>", self.0.len())
    }
}

/// An `env` map with every value hidden.
struct Redacted<'a>(&'a BTreeMap<String, String>);

impl fmt::Debug for Redacted<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map()
            .entries(self.0.keys().map(|k| (k, format_args!("***"))))
            .finish()
    }
}

impl fmt::Debug for SetupStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SetupStep::Checkout {
                path,
                url,
                git_ref,
                depth,
                username,
                token_var,
                env,
            } => f
                .debug_struct("Checkout")
                .field("path", path)
                .field("url", url)
                .field("git_ref", git_ref)
                .field("depth", depth)
                .field("username", username)
                .field("token_var", token_var)
                .field("env", &Redacted(env))
                .finish(),
            SetupStep::Run {
                cwd,
                argv,
                env,
                max_duration_ms,
            } => f
                .debug_struct("Run")
                .field("cwd", cwd)
                .field("argv", argv)
                .field("env", &Redacted(env))
                .field("max_duration_ms", max_duration_ms)
                .finish(),
        }
    }
}

impl fmt::Debug for JobMain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            JobMain::Command {
                argv,
                env,
                state_file,
            } => f
                .debug_struct("Command")
                .field("argv", argv)
                .field("env", &Redacted(env))
                .field("state_file", state_file)
                .finish(),
            JobMain::Agent(a) => f.debug_tuple("Agent").field(a).finish(),
        }
    }
}

impl fmt::Debug for AgentJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentJob")
            .field("runtime", &self.runtime)
            .field("prompt", &Length(&self.prompt))
            .field("model", &self.model)
            .field("effort", &self.effort)
            .field("max_budget_usd", &self.max_budget_usd)
            .field("system_prompt", &self.system_prompt.as_deref().map(Length))
            .field("output_schema", &self.output_schema)
            .field("allowed_tools", &self.allowed_tools)
            .field("disallowed_tools", &self.disallowed_tools)
            .field("permission_mode", &self.permission_mode)
            .field("files", &self.files.keys().collect::<Vec<_>>())
            .field("mcp", &self.mcp)
            .field("env", &Redacted(&self.env))
            .field("session", &self.session)
            .field("memory", &self.memory)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> BTreeMap<String, String> {
        BTreeMap::from([("SY_RUN_TOKEN".into(), "sy_run_plain-token".into())])
    }

    #[test]
    fn debug_shows_env_names_never_values() {
        let steps = [
            SetupStep::Checkout {
                path: "app".into(),
                url: "https://h/r.git".into(),
                git_ref: "main".into(),
                depth: None,
                username: None,
                token_var: Some("SY_RUN_TOKEN".into()),
                env: env(),
            },
            SetupStep::Run {
                cwd: ".".into(),
                argv: vec!["make".into()],
                env: env(),
                max_duration_ms: 1,
            },
        ];
        let agent = AgentJob {
            runtime: "claude_code".into(),
            prompt: "the prompt with hunter2-long".into(),
            model: "m".into(),
            effort: None,
            max_budget_usd: "1".into(),
            system_prompt: Some("be terse, hunter2-long".into()),
            output_schema: serde_json::json!({}),
            allowed_tools: vec![],
            disallowed_tools: vec![],
            permission_mode: "default".into(),
            files: BTreeMap::new(),
            mcp: vec![],
            env: env(),
            session: None,
            memory: Some(crate::runner::protocol::MemoryJob {
                files: BTreeMap::from([(
                    "notes".into(),
                    crate::runner::protocol::MemoryFileJob {
                        version: 1,
                        content: "# n\nhunter2-long".into(),
                    },
                )]),
                index: "hunter2-long".into(),
                instruction: String::new(),
                max_files: 1,
                max_bytes: 1,
            }),
        };
        let mains = [
            JobMain::Command {
                argv: vec!["sh".into()],
                env: env(),
                state_file: false,
            },
            JobMain::Agent(agent),
        ];
        let shown: Vec<String> = steps
            .iter()
            .map(|s| format!("{s:?}"))
            .chain(mains.iter().map(|m| format!("{m:?}")))
            .collect();
        for text in shown {
            assert!(text.contains(r#"{"SY_RUN_TOKEN": ***}"#), "{text}");
            assert!(!text.contains("plain-token"), "{text}");
            assert!(!text.contains("hunter2-long"), "{text}");
        }
        let agent = format!("{:?}", mains[1]);
        assert!(
            agent.contains(r#"prompt: <28 bytes>"#) && agent.contains("Some(<22 bytes>)"),
            "{agent}"
        );
    }
}
