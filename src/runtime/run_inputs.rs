//! What a command's or agent's run was given (issue #51), as `runs.inputs` records it: built from
//! the job exactly as it goes to the runner, so the run detail shows the rendered prompt or
//! script, not a template to fill in by hand.
//!
//! Never a secret (I4), and never an oracle for one:
//! - a variable the job masks (a scope variable, a setup credential, the run token) is `***`
//!   under its name, a command's script state (`SY_STATE_*`) is [`STATE`] — its value is state,
//!   not an input, and may hold a token —, a checkout's credential only `authenticated`;
//! - a value the reader already knows verbatim is recorded as it is, never compared with the
//!   secrets: [`KNOWN_VARS`] (the run's own id and slug) and every param's variable (the run's
//!   `input_redacted` shows the params raw). Scrubbing those would only turn a known string into
//!   a probe — "is this short secret a substring of my run id, of the param I chose?";
//! - other free text is masked against the run's secrets: the prompt, the system prompt, a
//!   script, a definition's env value, a checkout URL. Keys and structural fields (`kind`,
//!   `path`, `cwd`, `git_ref`, `username`, tool and file names, the reach) are never touched, so
//!   a short secret cannot mangle the shape — and they may carry a param's value (a ref, a path),
//!   which is known anyway;
//! - a secret of at least [`output::SHORT_SECRET_BYTES`] is masked where it occurs (`***`). A shorter
//!   one is not masked as a substring — `***` in the middle of known text would spell it out —
//!   instead a free-text field that contains it is replaced whole by [`CONTAINS_SECRET`]; that
//!   tells only that the field holds some short secret, never where or which. **Residual case:**
//!   an agent's prompt (template + params + `<input>`) and a checkout URL (template + params) mix
//!   definition text with param values. When a short secret occurs only inside a param's part,
//!   the field is still hidden whole, so a reader who chose the param learns that the secret is a
//!   substring of a string they know. Splitting the field by origin would need the renderer's
//!   spans; we accept this: it is bounded to secrets under 8 bytes, which are weak anyway;
//! - each free-text field is cut at [`MAX_TEXT_BYTES`] (after masking), ending [`TRUNCATED`].
//!
//! Which values the server replaced is said out of band, in `marks` (a JSON pointer → [`Mark`]),
//! so a free-text value that merely looks like a marker (a param `<state>`, a prompt ending
//! `… (truncated)`) is never shown as one. A `***` masked *inside* text is not marked.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

use crate::authz::Principal;
use crate::command::output::{self, Scrub};
use crate::exec::Job;
use crate::model::Slug;
use crate::resolve::EndpointPlan;
use crate::runner::protocol::{JobMain, SetupStep};

/// Endpoint slug → the names of the tools the agent reaches there.
pub(crate) type Reach = BTreeMap<String, Vec<String>>;

/// A free-text field holding a short secret, in place of its text.
pub(crate) use output::CONTAINS_SECRET;
/// A command's script-state variable (`SY_STATE_<NS>_<KEY>`), in place of its value.
pub(crate) const STATE: &str = "<state>";
/// The most bytes of one free-text field kept, its [`TRUNCATED`] included.
pub(crate) const MAX_TEXT_BYTES: usize = 64 * 1024;
/// What ends a cut field.
pub(crate) const TRUNCATED: &str = "… (truncated)";
/// The run's own variables, whose values its reader knows: recorded as they are.
pub(crate) const KNOWN_VARS: [&str; 3] = ["SY_RUN_ID", "SY_COMMAND", "SY_AGENT"];

/// What the server did to one recorded value (`marks`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mark {
    /// A masked variable: the value is `***`.
    Masked,
    /// A script-state variable: the value is [`STATE`].
    State,
    /// A field holding a short secret: the value is [`CONTAINS_SECRET`].
    Secret,
    /// A cut field: the value ends [`TRUNCATED`].
    Truncated,
}

impl Mark {
    fn as_str(self) -> &'static str {
        match self {
            Self::Masked => "masked",
            Self::State => "state",
            Self::Secret => "secret",
            Self::Truncated => "truncated",
        }
    }
}

/// The tools of each endpoint in `endpoints` that `who` — the run token's principal — sees,
/// as the plan has them (`EndpointPlan::visible_tools`, the filter behind `tools/list`).
pub(crate) fn reach<'a>(
    plan: &EndpointPlan,
    endpoints: impl IntoIterator<Item = &'a String>,
    who: &Principal,
) -> Reach {
    endpoints
        .into_iter()
        .map(|e| {
            let tools = e
                .parse::<Slug>()
                .ok()
                .and_then(|slug| plan.nested.get(&slug))
                .map(|p| p.visible_tools(who).map(|t| t.name.clone()).collect())
                .unwrap_or_default();
            (e.clone(), tools)
        })
        .collect()
}

/// The principal an agent's run token resolves to (`server::run_token`), whose view of the plan
/// is the reach: a space agent's is the run's own, its endpoints only (definer rights); a
/// personal agent's is its owner — `owner`, as the account gate loads them, else no rights at all
/// (the token would not authenticate) — narrowed to those endpoints. Never whoever started the
/// run: the CLI or another principal would see other tools than the token does.
pub(crate) fn token_principal(
    scope: crate::model::Scope,
    run_id: uuid::Uuid,
    endpoints: &BTreeSet<String>,
    owner: Option<Principal>,
) -> Principal {
    let endpoints: BTreeSet<Slug> = endpoints.iter().filter_map(|e| e.parse().ok()).collect();
    match scope {
        crate::model::Scope::Space => Principal::run_token(run_id, endpoints),
        crate::model::Scope::User(owner_id) => Principal::user(
            owner_id,
            owner.map(|p| p.perms).unwrap_or_default(),
            crate::authz::EndpointGrants::Only(endpoints),
        ),
    }
}

/// The owner as the run's own caller already holds them: `who` is the owner and its
/// permissions are the account's snapshot, loaded by the same gate when the request came in —
/// not a raw IdP token's (`Delegation::IdpToken`), which carries its own claim.
pub(crate) fn caller_as_owner(
    owner: uuid::Uuid,
    who: &Principal,
    delegation: &crate::credential::Delegation,
) -> Option<Principal> {
    let snapshot = !matches!(delegation, crate::credential::Delegation::IdpToken { .. });
    (who.subject == crate::authz::Subject::User(owner) && snapshot).then(|| who.clone())
}

impl super::Executor {
    /// A personal agent's owner for [`token_principal`]: the caller when they are the owner
    /// ([`caller_as_owner`]), else through the account gate; `None` without a gate, for a space
    /// agent or when the gate refuses.
    pub(super) async fn agent_owner(
        &self,
        scope: crate::model::Scope,
        spec: &super::RunSpec,
    ) -> Option<Principal> {
        let crate::model::Scope::User(owner) = scope else {
            return None;
        };
        if self.account_gate.is_some()
            && let Some(p) = caller_as_owner(owner, &spec.who, &spec.delegation)
        {
            return Some(p);
        }
        let gate = self.account_gate.as_ref()?;
        match gate(owner).await {
            Ok(p) => p,
            Err(e) => {
                tracing::error!(error = %e, "loading an agent's owner for its reach failed");
                None
            }
        }
    }

    /// Records `job`'s inputs on its run before it goes to a runner. A failure is logged, not a
    /// refusal: the run's audit record (snapshot, input, output, events) stands without them.
    pub(super) async fn record_inputs(&self, job: &Job, secrets: &[Vec<u8>], vars: &EnvVars<'_>) {
        let inputs = build(job, secrets, vars);
        if let Err(e) = self.stores.run().set_inputs(job.run_id, inputs).await {
            tracing::error!(error = %e, run_id = %job.run_id, "recording a run's inputs failed");
        }
    }
}

/// What [`build`] needs beside the job: the agent's reach, and the env variables it shows by
/// name rather than by scrubbing their value.
#[derive(Default)]
pub(crate) struct EnvVars<'a> {
    pub reach: Option<&'a Reach>,
    /// Script-state variables, shown as [`STATE`].
    pub state: BTreeSet<String>,
    /// The params' variables, recorded as they are (the reader knows their values).
    pub params: BTreeSet<String>,
}

/// How free text is shown: long secrets masked in place, a short one hiding the whole field.
fn scrub_text(scrub: &Scrub, text: &str) -> (String, Option<Mark>) {
    match scrub.field(text) {
        Some(masked) => cap(&masked),
        None => (CONTAINS_SECRET.to_owned(), Some(Mark::Secret)),
    }
}

fn cap(text: &str) -> (String, Option<Mark>) {
    let cut = crate::agent::chat::cut_marked(text, MAX_TEXT_BYTES, TRUNCATED);
    let mark = (cut.len() != text.len()).then_some(Mark::Truncated);
    (cut, mark)
}

/// A JSON pointer's reference token (RFC 6901).
fn token(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

/// Builds the record, collecting [`Mark`]s by JSON pointer.
struct Builder<'a> {
    job: &'a Job,
    vars: &'a EnvVars<'a>,
    scrub: Scrub,
    marks: BTreeMap<String, &'static str>,
}

impl Builder<'_> {
    fn mark(&mut self, path: String, mark: Option<Mark>) {
        if let Some(m) = mark {
            self.marks.insert(path, m.as_str());
        }
    }

    fn text(&mut self, path: String, s: &str) -> Value {
        let (text, mark) = scrub_text(&self.scrub, s);
        self.mark(path, mark);
        json!(text)
    }

    fn opt(&mut self, path: String, s: Option<&str>) -> Value {
        s.map_or(Value::Null, |s| self.text(path, s))
    }

    fn env(&mut self, path: &str, env: &BTreeMap<String, String>) -> Value {
        let mut shown = Map::new();
        for (k, v) in env {
            let at = format!("{path}/{}", token(k));
            let v = if self.job.mask.contains(k) {
                self.mark(at, Some(Mark::Masked));
                json!(output::MASK)
            } else if self.vars.state.contains(k) {
                self.mark(at, Some(Mark::State));
                json!(STATE)
            } else if self.vars.params.contains(k) || KNOWN_VARS.contains(&k.as_str()) {
                json!(v)
            } else {
                self.text(at, v)
            };
            shown.insert(k.clone(), v);
        }
        Value::Object(shown)
    }

    fn setup(&mut self, i: usize, step: &SetupStep) -> Value {
        match step {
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
                "url": self.text(format!("/setup/{i}/url"), url),
                "git_ref": git_ref,
                "depth": depth,
                "username": username,
                "authenticated": token_var.is_some(),
            }),
            SetupStep::Run {
                cwd,
                argv,
                env,
                max_duration_ms,
            } => json!({
                "kind": "run",
                "cwd": cwd,
                "script": self.opt(format!("/setup/{i}/script"), script_of(argv)),
                "env": self.env(&format!("/setup/{i}/env"), env),
                "max_duration_ms": max_duration_ms,
            }),
        }
    }

    fn main(&mut self) -> Value {
        let job = self.job;
        match &job.main {
            JobMain::Command {
                argv,
                env,
                state_file,
            } => json!({
                "kind": "command",
                "script": self.opt("/script".into(), script_of(argv)),
                "env": self.env("/env", env),
                "state_file": state_file,
            }),
            JobMain::Agent(a) => json!({
                "kind": "agent",
                "prompt": self.text("/prompt".into(), &a.prompt),
                "system_prompt": self.opt("/system_prompt".into(), a.system_prompt.as_deref()),
                "model": a.model,
                "effort": a.effort,
                "max_budget_usd": a.max_budget_usd,
                "permission_mode": a.permission_mode,
                "allowed_tools": a.allowed_tools,
                "disallowed_tools": a.disallowed_tools,
                "files": a.files.keys().collect::<Vec<_>>(),
                "reach": self.vars.reach,
                "env": self.env("/env", &a.env),
                "session": a.session.as_ref().map(|s| json!({
                    "session_id": s.session_id,
                    "resumed": s.resume.is_some(),
                })),
            }),
        }
    }
}

/// The shell text of a `/bin/sh -e -c <script>` argv.
fn script_of(argv: &[String]) -> Option<&str> {
    argv.last().map(String::as_str)
}

/// `job`'s inputs: free text scrubbed against `secrets` (raw values) and every masked variable
/// of the job, `vars` shown by name or as they are; `marks` says what was replaced.
pub(crate) fn build(job: &Job, secrets: &[Vec<u8>], vars: &EnvVars<'_>) -> Value {
    let mut all: Vec<Vec<u8>> = secrets.to_vec();
    all.extend(job.mask_values().into_iter().map(String::into_bytes));
    let mut b = Builder {
        job,
        vars,
        scrub: Scrub::new(all),
        marks: BTreeMap::new(),
    };
    let setup: Vec<Value> = job
        .setup
        .iter()
        .enumerate()
        .map(|(i, s)| b.setup(i, s))
        .collect();
    let mut inputs = b.main();
    inputs["setup"] = Value::Array(setup);
    inputs["max_duration_ms"] = json!(job.max_duration.as_millis() as u64);
    inputs["marks"] = json!(b.marks);
    inputs
}

#[cfg(test)]
#[path = "run_inputs_tests.rs"]
mod tests;
