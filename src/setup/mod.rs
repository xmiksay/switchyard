//! Setup steps, the server's pure half (roadmap Fáze 7, design §4): the static rules every
//! command's and agent's `setup` passes on every write ([`check`]), and the rendering of the
//! steps into the lease's protocol steps with the run's params and credentials ([`render`]).
//! The runner runs them (`exec::local`, `exec::checkout`); [`crate::resolve`] plans their
//! instances (a `token`/`app` instance of the package's scope whose origin is the checkout URL's,
//! I5).

use std::collections::{BTreeMap, BTreeSet};

use crate::command::check::check_env_name;
use crate::exec::checkout::valid_ref;
use crate::model::setup::MAX_STEPS;
use crate::model::{GitRef, SetupStep, command_limits as limits};
use crate::runner::protocol as wire;
use crate::secret::Secret;

/// Names a checkout's path or a run's `cwd` may never start with: the agent's configuration and
/// switchyard's own files.
const FORBIDDEN_TOP: &[&str] = &[".claude", ".mcp.json", ".sy", ".git"];

/// The variable a checkout's credential travels in (lease only, never a process env).
pub const TOKEN_VAR: &str = "SY_GIT_TOKEN";

/// A workspace-relative path: no absolute path, no `..`, no forbidden top-level name.
pub fn check_rel_path(what: &str, path: &str, allow_empty: bool) -> Result<(), String> {
    if path.is_empty() {
        return if allow_empty {
            Ok(())
        } else {
            Err(format!("{what} must not be empty"))
        };
    }
    let parts: Vec<&str> = path.split('/').collect();
    if path.starts_with('/')
        || path.len() > 255
        || parts
            .iter()
            .any(|p| p.is_empty() || *p == ".." || *p == "." || p.contains('\0'))
    {
        return Err(format!(
            "{what} {path:?} must be a relative path inside the workspace"
        ));
    }
    if FORBIDDEN_TOP.contains(&parts[0]) {
        return Err(format!("{what} {path:?} must not touch {}", parts[0]));
    }
    Ok(())
}

/// Every static rule of `steps` for a package whose params are `params` (name → has a
/// pattern), as messages (empty: valid).
pub fn check(steps: &[SetupStep], params: &BTreeMap<String, bool>) -> Vec<String> {
    let mut errors = Vec::new();
    if steps.len() > MAX_STEPS {
        errors.push(format!(
            "setup has {} steps (at most {MAX_STEPS})",
            steps.len()
        ));
    }
    for (i, step) in steps.iter().enumerate() {
        let mut push = |m: String| errors.push(format!("setup[{i}]: {m}"));
        match step {
            SetupStep::Checkout(c) => {
                for e in url_template::check(&c.url, params) {
                    push(e);
                }
                if let Err(e) = check_rel_path("path", &c.path, false) {
                    push(e);
                }
                match &c.git_ref {
                    GitRef::Static(r) if !valid_ref(r) => {
                        push(format!("ref {r:?} must match [A-Za-z0-9._/-]{{1,255}}"))
                    }
                    GitRef::Param { param } => match params.get(param) {
                        None => push(format!("ref names param {param:?}, which is not declared")),
                        Some(false) => push(format!(
                            "ref param {param:?} must have a pattern (its value becomes a git ref)"
                        )),
                        Some(true) => {}
                    },
                    GitRef::Static(_) => {}
                }
                if c.depth.is_some_and(|d| !(1..=100_000).contains(&d)) {
                    push("depth must be between 1 and 100000".into());
                }
                if let Some(a) = &c.auth
                    && a.parse::<crate::model::Slug>().is_err()
                {
                    push(format!("auth {a:?} is not an instance slug"));
                }
                if let Some(u) = &c.username
                    && (u.is_empty() || u.len() > 64 || u.contains([':', '\n', '\r', '\0']))
                {
                    push("username must be 1-64 characters without ':' or newlines".into());
                }
            }
            SetupStep::Run(r) => {
                if r.script.is_empty() || r.script.len() > limits::MAX_SCRIPT_LINES {
                    push(format!(
                        "script must have 1-{} lines",
                        limits::MAX_SCRIPT_LINES
                    ));
                }
                for (j, line) in r.script.iter().enumerate() {
                    if line.trim().is_empty()
                        || line.contains('\0')
                        || line.len() > limits::MAX_LINE_BYTES
                    {
                        push(format!("script[{j}] is empty, holds NUL or is too long"));
                    }
                }
                if let Err(e) = check_rel_path("cwd", &r.cwd, true) {
                    push(e);
                }
                for name in r.env.keys() {
                    if let Err(e) = check_env_name(name) {
                        push(e);
                    }
                    if params.contains_key(name) {
                        push(format!("variable {name:?} is set twice (env or a param)"));
                    }
                }
                for e in crate::model::var::check_names("vars", &r.vars, &|n| {
                    r.env.contains_key(n) || params.contains_key(n)
                }) {
                    push(e);
                }
                let max = limits::MAX_DURATION.as_millis() as u64;
                if !(1000..=max).contains(&r.max_duration_ms) {
                    push(format!("max_duration_ms must be between 1000 and {max}"));
                }
            }
        }
    }
    errors
}

/// Why the steps cannot be rendered for this run.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RenderError {
    #[error("setup[{step}]: ref param {param:?} has no value")]
    MissingRef { step: usize, param: String },
    #[error("setup[{step}]: ref {value:?} is not a valid git ref")]
    BadRef { step: usize, value: String },
    #[error("setup[{step}]: url param {param:?} has no value or is not a valid path")]
    BadUrlParam { step: usize, param: String },
    #[error("setup[{step}]: the filled-in checkout url is not valid")]
    BadUrl { step: usize },
    #[error("setup[{step}]: no credential for instance {instance:?}")]
    MissingCredential { step: usize, instance: String },
    #[error("missing_var: setup[{step}] names variable {var:?}, which is not set in its scope")]
    MissingVar { step: usize, var: String },
}

/// The steps as the lease carries them, and the variables to mask. `params_env` is the run's
/// params as variables (`command::render`), `credentials` instance slug → raw credential,
/// `vars` the scope variables' values by name.
pub fn render(
    steps: &[SetupStep],
    params_env: &BTreeMap<String, String>,
    credentials: &BTreeMap<String, Secret>,
    vars: &BTreeMap<String, Secret>,
) -> Result<(Vec<wire::SetupStep>, BTreeSet<String>), RenderError> {
    let mut out = Vec::with_capacity(steps.len());
    let mut mask = BTreeSet::new();
    for (i, step) in steps.iter().enumerate() {
        let cred = |instance: &str| {
            credentials
                .get(instance)
                .map(|s| s.expose_for_process().to_owned())
                .ok_or_else(|| RenderError::MissingCredential {
                    step: i,
                    instance: instance.to_owned(),
                })
        };
        match step {
            SetupStep::Checkout(c) => {
                let git_ref = match &c.git_ref {
                    GitRef::Static(r) => r.clone(),
                    GitRef::Param { param } => {
                        params_env
                            .get(param)
                            .cloned()
                            .ok_or_else(|| RenderError::MissingRef {
                                step: i,
                                param: param.clone(),
                            })?
                    }
                };
                if !valid_ref(&git_ref) {
                    return Err(RenderError::BadRef {
                        step: i,
                        value: git_ref,
                    });
                }
                let url = url_template::fill(&c.url, params_env).map_err(|e| match e {
                    url_template::FillError::BadParam(param) => {
                        RenderError::BadUrlParam { step: i, param }
                    }
                    url_template::FillError::BadUrl => RenderError::BadUrl { step: i },
                })?;
                let mut env = BTreeMap::new();
                if let Some(a) = &c.auth {
                    env.insert(TOKEN_VAR.to_owned(), cred(a)?);
                    mask.insert(TOKEN_VAR.to_owned());
                }
                out.push(wire::SetupStep::Checkout {
                    path: c.path.clone(),
                    url,
                    git_ref,
                    depth: c.depth,
                    username: c.username.clone(),
                    token_var: c.auth.as_ref().map(|_| TOKEN_VAR.to_owned()),
                    env,
                });
            }
            SetupStep::Run(r) => {
                let mut env = params_env.clone();
                env.extend(r.env.clone());
                for var in &r.vars {
                    let value = vars.get(var).ok_or_else(|| RenderError::MissingVar {
                        step: i,
                        var: var.clone(),
                    })?;
                    env.insert(var.clone(), value.expose_for_process().to_owned());
                    mask.insert(var.clone());
                }
                let mut argv: Vec<String> = crate::command::render::SHELL
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect();
                argv.push(crate::command::render::shell_script(&r.script));
                out.push(wire::SetupStep::Run {
                    cwd: r.cwd.clone(),
                    argv,
                    env,
                    max_duration_ms: r.max_duration_ms,
                });
            }
        }
    }
    Ok((out, mask))
}

#[cfg(test)]
mod tests;
pub mod url_template;
