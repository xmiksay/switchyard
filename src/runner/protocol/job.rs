//! The job half of protocol v2–v4 (roadmap Fáze 7, 8, issue #51): what a `lease` asks a runner to
//! do — the setup steps (`checkout`, `run`) and the main process ([`JobMain`]: a command or an
//! agent) — what each setup step's `setup` frame reports (v4: its exit and a checkout's commit)
//! and what its `finish` reports back. Pure serde; both sides share it. Every map that may hold a
//! credential is an `env` and the lease's `mask` names its variables (I4).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[path = "job_debug.rs"]
mod debug;

/// One step run in the run's workspace before the main process (design §4). `Debug` prints its
/// `env` values as `***` (`job_debug`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SetupStep {
    /// `git init` + `fetch --depth` + `checkout --detach FETCH_HEAD` into `ws/<path>`. The
    /// credential, if any, is `env[token_var]` and reaches only that `git` process as an
    /// `http.<origin>/.extraHeader` through `GIT_CONFIG_*` — never `.git/config`.
    Checkout {
        path: String,
        url: String,
        git_ref: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        depth: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        username: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token_var: Option<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    /// Shell lines (one `/bin/sh -e -c` argv) in `ws/<cwd>`.
    Run {
        cwd: String,
        argv: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
        max_duration_ms: u64,
    },
}

impl SetupStep {
    pub fn env(&self) -> &BTreeMap<String, String> {
        match self {
            SetupStep::Checkout { env, .. } | SetupStep::Run { env, .. } => env,
        }
    }
}

/// How one setup step ended (protocol v4, issue #51), sent as a `setup` frame as soon as its
/// process exits (or failed to start: no exit code) — a cancelled job still leaves the commits
/// it checked out on its run. Holds no
/// text a secret could hide in: numbers and a commit id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupReport {
    /// The step's index in the lease's `setup`.
    pub step: u32,
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub timed_out: bool,
    pub duration_ms: u64,
    /// A `checkout`'s `HEAD` once it succeeded: 40 (SHA-1) or 64 (SHA-256) lowercase hex digits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
}

impl SetupReport {
    /// A commit id as git writes it into a detached `HEAD`.
    pub fn valid_commit(c: &str) -> bool {
        matches!(c.len(), 40 | 64) && c.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    }
}

/// The main process of a lease. `Debug` prints its `env` values as `***` (`job_debug`).
// A wire frame lives for one send; boxing its big variant would only add noise to every match.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum JobMain {
    /// A command's script. The runner adds `SY_RESULT` (always) and `SY_STATE` (with
    /// `state_file`) pointing into the run's private `.sy/` directory, and reads both back.
    Command {
        argv: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
        #[serde(default)]
        state_file: bool,
    },
    Agent(AgentJob),
}

impl JobMain {
    pub fn env(&self) -> &BTreeMap<String, String> {
        match self {
            JobMain::Command { env, .. } => env,
            JobMain::Agent(a) => &a.env,
        }
    }
}

/// A oneshot agent (design §8). No account travels here (Rozhodnutí 7/Q2): the runner's operator
/// logged its CLI in; the daemon runs it with its own allowlisted environment. `Debug` prints its
/// `env` values (the run token) as `***` (`job_debug`).
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentJob {
    /// `claude_code`, the only runtime today.
    pub runtime: String,
    pub prompt: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Decimal text (`--max-budget-usd`).
    pub max_budget_usd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    pub output_schema: Value,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub disallowed_tools: Vec<String>,
    pub permission_mode: String,
    /// `ws/`-relative path → text (`.claude/agents/*.md`, `.claude/skills/**`), rendered by the
    /// server. No `.claude/settings.json` (#49): the tool rules are the flags above; a runner
    /// skips one an older server still sends.
    #[serde(default)]
    pub files: BTreeMap<String, String>,
    /// Endpoint slugs the agent reaches over MCP with its run token (`.mcp.json`).
    #[serde(default)]
    pub mcp: Vec<String>,
    /// `SY_RUN_TOKEN`, `SY_RUN_ID`, `SY_AGENT`.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// An interactive session (Fáze 8): `prompt` is its first stdin message, later ones come as
    /// `input` frames. `None`: a oneshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionJob>,
    /// The agent's memory as of the run's start (v5, issue #65); `None`: memory is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<super::MemoryJob>,
}

/// What makes an agent job a session's run (Fáze 8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionJob {
    /// The workspace is `{workdir}/sessions/{session_id}` and outlives the run.
    pub session_id: uuid::Uuid,
    /// After a turn's end with no new message, stdin is closed and the CLI ends.
    pub idle_timeout_ms: u64,
    /// How long the workspace is kept after the run ends.
    pub workspace_ttl_ms: u64,
    /// The CLI's session to continue (`--resume`); the workspace must exist then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<String>,
}

/// The `result` subtypes the server compares (`runtime::agent_result`): a runner reports them as
/// the CLI wrote them, even when masking would change one (`agent::runtime::stream`).
pub const SUBTYPE_SUCCESS: &str = "success";
pub const SUBTYPE_MAX_BUDGET: &str = "error_max_budget_usd";
pub const SUBTYPE_MAX_TURNS: &str = "error_max_turns";
pub const COMPARED_SUBTYPES: [&str; 3] = [SUBTYPE_SUCCESS, SUBTYPE_MAX_BUDGET, SUBTYPE_MAX_TURNS];

/// What every switchyard MCP server's name in an agent's `.mcp.json` starts with: the server
/// tells a failed switchyard endpoint by it, so a runner keeps it when masking changes a name.
pub const SY_SERVER_PREFIX: &str = "sy-";

/// What the runner saw of an agent's run (from its stream-json), masked. `subtype` and
/// `mcp_failed` keep the constants the server compares ([`COMPARED_SUBTYPES`],
/// [`SY_SERVER_PREFIX`]); `structured_output` is left out when a secret lies outside its strings
/// (`command::output::masked_json`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentReport {
    #[serde(default)]
    pub cli_version: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// The `result` event's `subtype`; `None` when it never came.
    #[serde(default)]
    pub subtype: Option<String>,
    #[serde(default)]
    pub is_error: bool,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub structured_output: Option<Value>,
    #[serde(default)]
    pub total_cost_usd: Option<f64>,
    #[serde(default)]
    pub num_turns: Option<u32>,
    #[serde(default)]
    pub session_id: Option<String>,
    /// MCP servers `system/init` reported as not connected.
    #[serde(default)]
    pub mcp_failed: Vec<String>,
    /// The CLI said it is not logged in (Rozhodnutí 7/Q2: the operator's job).
    #[serde(default)]
    pub not_logged_in: bool,
    /// A session's stdin was closed after its idle timeout (Fáze 8): the process ended on it.
    #[serde(default)]
    pub idle_closed: bool,
}

/// One turn of an agent process ended (the CLI's `result`, Fáze 8), masked.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnReport {
    /// 1-based, within this process.
    pub turn: u32,
    #[serde(default)]
    pub subtype: Option<String>,
    #[serde(default)]
    pub is_error: bool,
    /// The turn's final text, at most 4 KiB.
    #[serde(default)]
    pub text: Option<String>,
    /// What this turn cost (the growth of the process's cumulative total).
    #[serde(default)]
    pub cost_usd: Option<f64>,
    #[serde(default)]
    pub total_cost_usd: Option<f64>,
    /// The CLI's own session id (`--resume`).
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub num_turns: Option<u32>,
}

/// One stream's (or file's) content as a runner reports it: already masked and cut.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamResult {
    pub text: String,
    pub bytes: u64,
    pub truncated: bool,
}

/// How a lease ended.
// A wire frame lives for one send; boxing its big variant would only add noise to every match.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum JobResult {
    Exited {
        exit_code: Option<i32>,
        signal: Option<i32>,
        timed_out: bool,
        duration_ms: u64,
        queued_ms: u64,
        stdout: StreamResult,
        stderr: StreamResult,
        /// `$SY_RESULT` (a command; `None`: not written).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<StreamResult>,
        /// `$SY_STATE` (a command with `state_file`; `None`: not written).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state: Option<StreamResult>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<AgentReport>,
    },
    /// A setup step failed (index `step`; `setup.len()`: preparing the agent's workspace after
    /// the steps); the main process never started.
    SetupFailed {
        step: u32,
        exit_code: Option<i32>,
        timed_out: bool,
        message: String,
        duration_ms: u64,
        queued_ms: u64,
        stdout: StreamResult,
        stderr: StreamResult,
    },
    SpawnFailed {
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jobs_round_trip_and_refuse_unknown_fields() {
        let main = JobMain::Agent(AgentJob {
            runtime: "claude_code".into(),
            prompt: "p".into(),
            model: "m".into(),
            effort: None,
            max_budget_usd: "1.5".into(),
            system_prompt: None,
            output_schema: serde_json::json!({"type": "object"}),
            allowed_tools: vec!["Read".into()],
            disallowed_tools: vec![],
            permission_mode: "default".into(),
            files: BTreeMap::new(),
            mcp: vec!["e".into()],
            env: BTreeMap::from([("SY_RUN_TOKEN".into(), "t".into())]),
            session: Some(SessionJob {
                session_id: uuid::Uuid::nil(),
                idle_timeout_ms: 10_000,
                workspace_ttl_ms: 60_000,
                resume: Some("sess-1".into()),
            }),
            memory: None,
        });
        let text = serde_json::to_string(&main).unwrap();
        assert_eq!(serde_json::from_str::<JobMain>(&text).unwrap(), main);
        let step = SetupStep::Checkout {
            path: "app".into(),
            url: "https://h/r.git".into(),
            git_ref: "main".into(),
            depth: Some(1),
            username: None,
            token_var: Some("T".into()),
            env: BTreeMap::from([("T".into(), "s".into())]),
        };
        let text = serde_json::to_string(&step).unwrap();
        assert_eq!(serde_json::from_str::<SetupStep>(&text).unwrap(), step);
        assert!(serde_json::from_str::<JobMain>(r#"{"kind":"command","argv":[],"x":1}"#).is_err());
        let finish = JobResult::SetupFailed {
            step: 1,
            exit_code: Some(3),
            timed_out: false,
            message: "m".into(),
            duration_ms: 1,
            queued_ms: 0,
            stdout: StreamResult {
                text: String::new(),
                bytes: 0,
                truncated: false,
            },
            stderr: StreamResult {
                text: String::new(),
                bytes: 0,
                truncated: false,
            },
        };
        let text = serde_json::to_string(&finish).unwrap();
        assert_eq!(serde_json::from_str::<JobResult>(&text).unwrap(), finish);
    }

    #[test]
    fn a_setup_report_round_trips_and_commits_are_hex_ids() {
        let report = SetupReport {
            step: 0,
            exit_code: Some(0),
            timed_out: false,
            duration_ms: 12,
            commit: Some("a".repeat(40)),
        };
        let text = serde_json::to_string(&report).unwrap();
        assert_eq!(serde_json::from_str::<SetupReport>(&text).unwrap(), report);
        assert!(
            serde_json::from_str::<SetupReport>(
                r#"{"step":0,"exit_code":0,"duration_ms":1,"x":1}"#
            )
            .is_err()
        );
        assert!(SetupReport::valid_commit(&"0f".repeat(20)));
        assert!(SetupReport::valid_commit(&"ab".repeat(32)));
        for bad in [
            "",
            "abc",
            &"A".repeat(40),
            &"g".repeat(40),
            &"a".repeat(41),
            "ref: refs/heads/main",
        ] {
            assert!(!SetupReport::valid_commit(bad), "{bad}");
        }
    }
}
