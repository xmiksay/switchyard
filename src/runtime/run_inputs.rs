//! What a command's or agent's run was given (issue #51), as `runs.inputs` records it: built from
//! the job exactly as it goes to the runner, so the run detail shows the rendered prompt or
//! script, not a template to fill in by hand.
//!
//! Never a secret (I4), and never an oracle for one:
//! - a variable the job masks (a scope variable, a setup credential, the run token) is `***`
//!   under its name, a command's script state (`SY_STATE_*`) is [`STATE`] — its value is state,
//!   not an input, and may hold a token —, a checkout's credential only `authenticated`;
//! - only free text is masked against the run's secrets: the prompt, the system prompt, a
//!   script, an env value, a checkout URL. Keys and structural fields (`kind`, paths, refs, tool
//!   and file names, the reach) are never touched, so a short secret cannot mangle the shape;
//! - a secret of at least [`SHORT_SECRET_BYTES`] is masked where it occurs (`***`). A shorter
//!   one is not masked as a substring — the reader knows the template and the params, so a `***`
//!   in the middle of known text would spell the value out — instead a free-text field that
//!   contains it is replaced whole by [`CONTAINS_SECRET`]; that tells only that the field holds
//!   some short secret, never where or which;
//! - each free-text field is cut at [`MAX_TEXT_BYTES`] (after masking), ending [`TRUNCATED`].

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

use crate::command::output;
use crate::exec::Job;
use crate::model::Slug;
use crate::resolve::EndpointPlan;
use crate::resolve::agent::PlannedAgent;
use crate::runner::protocol::{JobMain, SetupStep};

/// Endpoint slug → the names of the tools the agent reaches there.
pub(crate) type Reach = BTreeMap<String, Vec<String>>;

/// A secret shorter than this is never masked as a substring (see the module doc).
pub(crate) const SHORT_SECRET_BYTES: usize = 8;
/// A free-text field holding a short secret, in place of its text.
pub(crate) const CONTAINS_SECRET: &str = "*** (contains a secret)";
/// A command's script-state variable (`SY_STATE_<NS>_<KEY>`), in place of its value.
pub(crate) const STATE: &str = "<state>";
/// The most bytes of one free-text field kept.
pub(crate) const MAX_TEXT_BYTES: usize = 64 * 1024;
/// What ends a cut field.
pub(crate) const TRUNCATED: &str = "… (truncated)";

/// The tools of each endpoint `agent` names, as its plan has them.
pub(crate) fn reach(plan: &EndpointPlan, agent: &PlannedAgent) -> Reach {
    agent
        .def
        .spec
        .endpoints
        .iter()
        .map(|e| {
            let tools = e
                .parse::<Slug>()
                .ok()
                .and_then(|slug| plan.nested.get(&slug))
                .map(|p| p.tools.iter().map(|t| t.name.clone()).collect())
                .unwrap_or_default();
            (e.clone(), tools)
        })
        .collect()
}

impl super::Executor {
    /// Records `job`'s inputs on its run before it goes to a runner. A failure is logged, not a
    /// refusal: the run's audit record (snapshot, input, output, events) stands without them.
    pub(super) async fn record_inputs(
        &self,
        job: &Job,
        secrets: &[Vec<u8>],
        reach: Option<&Reach>,
        state: &BTreeSet<String>,
    ) {
        let inputs = build(job, secrets, reach, state);
        if let Err(e) = self.stores.run().set_inputs(job.run_id, inputs).await {
            tracing::error!(error = %e, run_id = %job.run_id, "recording a run's inputs failed");
        }
    }
}

/// How free text is shown: long secrets masked in place, a short one hiding the whole field.
struct Scrub {
    long: Vec<Vec<u8>>,
    short: Vec<Vec<u8>>,
}

impl Scrub {
    fn new(secrets: Vec<Vec<u8>>) -> Self {
        let (long, short) = secrets
            .into_iter()
            .filter(|s| !s.is_empty())
            .partition(|s| s.len() >= SHORT_SECRET_BYTES);
        Self { long, short }
    }

    fn text(&self, text: &str) -> String {
        let masked = output::mask_text(text, &self.long);
        let bytes = masked.as_bytes();
        if self
            .short
            .iter()
            .any(|s| bytes.windows(s.len()).any(|w| w == s.as_slice()))
        {
            return CONTAINS_SECRET.to_owned();
        }
        cap(masked)
    }
}

fn cap(mut text: String) -> String {
    if text.len() <= MAX_TEXT_BYTES {
        return text;
    }
    let mut end = MAX_TEXT_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text.push_str(TRUNCATED);
    text
}

/// The shell text of a `/bin/sh -e -c <script>` argv.
fn script_of(argv: &[String]) -> Option<&str> {
    argv.last().map(String::as_str)
}

/// `job`'s inputs: free text scrubbed against `secrets` (raw values) and every masked variable
/// of the job; the variables named in `state` shown as [`STATE`].
pub(crate) fn build(
    job: &Job,
    secrets: &[Vec<u8>],
    reach: Option<&Reach>,
    state: &BTreeSet<String>,
) -> Value {
    let mut all: Vec<Vec<u8>> = secrets.to_vec();
    all.extend(job.mask_values().into_iter().map(String::into_bytes));
    let scrub = Scrub::new(all);
    let text = |s: &str| json!(scrub.text(s));
    let opt = |s: Option<&str>| s.map_or(Value::Null, text);
    let env = |e: &BTreeMap<String, String>| -> Value {
        let shown: Map<String, Value> = e
            .iter()
            .map(|(k, v)| {
                let v = if job.mask.contains(k) {
                    json!(output::MASK)
                } else if state.contains(k) {
                    json!(STATE)
                } else {
                    text(v)
                };
                (k.clone(), v)
            })
            .collect();
        Value::Object(shown)
    };
    let setup: Vec<Value> = job
        .setup
        .iter()
        .map(|s| match s {
            SetupStep::Checkout {
                path,
                url,
                git_ref,
                depth,
                username,
                token_var,
                env: _,
            } => json!({
                "kind": "checkout",
                "path": path,
                "url": text(url),
                "git_ref": git_ref,
                "depth": depth,
                "username": username,
                "authenticated": token_var.is_some(),
            }),
            SetupStep::Run {
                cwd,
                argv,
                env: e,
                max_duration_ms,
            } => json!({
                "kind": "run",
                "cwd": cwd,
                "script": opt(script_of(argv)),
                "env": env(e),
                "max_duration_ms": max_duration_ms,
            }),
        })
        .collect();
    let mut inputs = match &job.main {
        JobMain::Command {
            argv,
            env: e,
            state_file,
        } => json!({
            "kind": "command",
            "script": opt(script_of(argv)),
            "env": env(e),
            "state_file": state_file,
        }),
        JobMain::Agent(a) => json!({
            "kind": "agent",
            "prompt": text(&a.prompt),
            "system_prompt": opt(a.system_prompt.as_deref()),
            "model": a.model,
            "effort": a.effort,
            "max_budget_usd": a.max_budget_usd,
            "permission_mode": a.permission_mode,
            "allowed_tools": a.allowed_tools,
            "disallowed_tools": a.disallowed_tools,
            "files": a.files.keys().collect::<Vec<_>>(),
            "reach": reach,
            "env": env(&a.env),
            "session": a.session.as_ref().map(|s| json!({
                "session_id": s.session_id,
                "resumed": s.resume.is_some(),
            })),
        }),
    };
    inputs["setup"] = Value::Array(setup);
    inputs["max_duration_ms"] = json!(job.max_duration.as_millis() as u64);
    inputs
}

#[cfg(test)]
#[path = "run_inputs_tests.rs"]
mod tests;
