//! [`AgentRuntime`] — the one seam for an agent CLI on a runner (design §8, §11): how its
//! process is prepared in the run's workspace, how one line of its output is observed, and what
//! is reported when it ends. One implementation today, [`ClaudeCode`]; others (Codex, …) later.
//! It lives in the daemon; the server never runs it.

mod claude_code;
mod claude_ws;
mod passthrough;
pub mod stream;
mod stream_chat;
mod stream_scrub;

use std::collections::BTreeMap;

pub use claude_code::{ClaudeCode, ClaudeConfig};

/// The daemon variables an agent's CLI receives.
pub fn claude_code_passthrough() -> &'static [&'static str] {
    passthrough::PASSTHROUGH
}

/// Of [`claude_code_passthrough`], the ones that log the CLI in (credentials).
pub fn claude_code_login_vars() -> &'static [&'static str] {
    passthrough::SECRET_PASSTHROUGH
}
pub use stream::{Observed, Seen};
pub use stream_chat::ChatState;

use crate::exec::Workspace;
use crate::runner::protocol::{AgentJob, AgentReport};

/// The main process of an agent job.
pub struct Prepared {
    /// `argv[0]` absolute.
    pub argv: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// Values of `env` the output must never show (the operator's own credentials).
    pub secrets: Vec<String>,
}

pub trait AgentRuntime: Send + Sync {
    /// Writes the job's files into `ws/` and returns the process (over `base`, the runner's
    /// minimal environment).
    fn prepare(
        &self,
        job: &AgentJob,
        ws: &Workspace,
        base: BTreeMap<String, String>,
    ) -> Result<Prepared, String>;

    /// One raw line of stdout without the run's secrets, before it is observed or handed on: a
    /// long secret masked in place, a short one hiding the free-text field it is in (the
    /// transcript, as the run's inputs).
    fn scrub(&self, line: &str, scrub: &crate::command::output::Scrub) -> String;

    /// One line of stdout, `raw` and `shown` (the same line after [`Self::scrub`]): the turn it
    /// ended, if any, and its chat items. Exact values the server needs whole (session id, cost,
    /// the raw text of `structured_output`) come from `raw`, everything shown as text from
    /// `shown`. Tolerant: an unknown or broken line shows nothing.
    fn observe(&self, state: &mut Observed, raw: &str, shown: &str) -> Seen;

    /// One message for a session process's stdin (one line, without its newline).
    fn input_line(&self, text: &str) -> String;

    /// The report once the process ended, from what was observed and its (masked) stderr, with
    /// `secrets` out of what it takes from the raw lines (`structured_output`).
    fn report(&self, state: Observed, stderr: &str, secrets: &[String]) -> AgentReport;
}
