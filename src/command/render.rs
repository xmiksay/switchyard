//! Caller arguments to what a runner executes (Rozhodnutí 6/O1) — one pure function shared by
//! the preview, the test run and every real run, so what a human previews is what runs.
//!
//! The script is the definition's own text, never touched by an argument: every parameter's
//! value reaches the process only as the environment variable of its name (strings verbatim,
//! numbers and booleans as their JSON text, a `string_array` one item per line). A value is
//! refused when it holds NUL, fails its `pattern`, or — an array item — holds a newline.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;

use crate::model::{CommandDef, command_limits as limits};
use crate::schema::{ValidationError, bind_args, omit_null_optionals};

/// The shell every script runs in, and its flags: `-e` ends the job at the first failing line.
pub const SHELL: [&str; 3] = ["/bin/sh", "-e", "-c"];

/// Why arguments cannot become a job. Model-visible: names the param, never echoes a value.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize)]
#[serde(tag = "error", rename_all = "snake_case")]
pub enum ArgError {
    #[error(transparent)]
    Args(#[from] ValidationError),
    #[error("parameter {param:?}: the value does not match its pattern")]
    Pattern { param: String },
    #[error("parameter {param:?}: the value contains NUL")]
    Nul { param: String },
    #[error("parameter {param:?}: an array item contains a newline")]
    Newline { param: String },
    #[error("the arguments exceed {max_bytes} bytes")]
    TooLarge { max_bytes: usize },
    /// The definition itself is broken (cannot happen for a validated one).
    #[error("the command definition is invalid: {message}")]
    Definition { message: String },
}

impl ArgError {
    /// The param a refusal names, if any.
    pub fn param(&self) -> Option<&str> {
        match self {
            ArgError::Args(ValidationError::UnknownParam { param })
            | ArgError::Args(ValidationError::MissingRequired { param })
            | ArgError::Args(ValidationError::WrongType { param, .. })
            | ArgError::Args(ValidationError::NotInEnum { param })
            | ArgError::Pattern { param }
            | ArgError::Nul { param }
            | ArgError::Newline { param } => Some(param),
            _ => None,
        }
    }
}

/// What a run executes: the shell's argv (the script as one `-c` text) and the parameters'
/// variables. The static `env`, the scope `vars` and the run's `SY_*` are added by the runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Rendered {
    pub argv: Vec<String>,
    pub params_env: BTreeMap<String, String>,
}

/// Renders `def` for `args` (a JSON object).
pub fn render(def: &CommandDef, args: &Value) -> Result<Rendered, ArgError> {
    let params_env = render_params(&def.params, args)?;
    let mut argv: Vec<String> = SHELL.iter().map(|s| (*s).to_owned()).collect();
    argv.push(shell_script(&def.script));
    Ok(Rendered { argv, params_env })
}

/// The params' variables for `args` (a JSON object) — a command's, or an agent's `vars` (Fáze 7).
pub fn render_params(
    params: &[crate::model::CommandParam],
    args: &Value,
) -> Result<BTreeMap<String, String>, ArgError> {
    let plain: Vec<crate::model::Param> = params.iter().map(|p| p.param.clone()).collect();
    let bound = bind_args(&plain, &omit_null_optionals(&plain, args))?;
    let mut env = BTreeMap::new();
    let mut bytes = 0;
    for p in params {
        let name = &p.param.name;
        let Some(value) = bound.get(name) else {
            continue;
        };
        let pattern = match &p.pattern {
            Some(pattern) => Some(regex::Regex::new(&format!("^(?:{pattern})$")).map_err(|e| {
                ArgError::Definition {
                    message: format!("param {name:?} pattern: {e}"),
                }
            })?),
            None => None,
        };
        let check = |text: &str| -> Result<(), ArgError> {
            if text.contains('\0') {
                return Err(ArgError::Nul {
                    param: name.clone(),
                });
            }
            if pattern.as_ref().is_some_and(|re| !re.is_match(text)) {
                return Err(ArgError::Pattern {
                    param: name.clone(),
                });
            }
            Ok(())
        };
        let text = match value {
            Value::Array(items) => {
                let mut lines = Vec::with_capacity(items.len());
                for item in items {
                    let t = scalar_text(item);
                    check(&t)?;
                    if t.contains('\n') {
                        return Err(ArgError::Newline {
                            param: name.clone(),
                        });
                    }
                    lines.push(t);
                }
                lines.join("\n")
            }
            other => {
                let t = scalar_text(other);
                check(&t)?;
                t
            }
        };
        bytes += name.len() + text.len() + 2;
        env.insert(name.clone(), text);
    }
    if bytes > limits::MAX_ARG_BYTES {
        return Err(ArgError::TooLarge {
            max_bytes: limits::MAX_ARG_BYTES,
        });
    }
    Ok(env)
}

/// The script text: before each line, the line itself is printed as `$ <line>` on stdout,
/// interleaved with the output like a CI job log — so a command's value (its stdout) carries the
/// echo too, until Fáze 7 adds a dedicated way to return one. Quoted so the shell prints it and
/// never evaluates it.
pub fn shell_script(lines: &[String]) -> String {
    let mut out = String::new();
    for line in lines {
        out.push_str("printf '%s\\n' ");
        out.push_str(&single_quoted(&format!("$ {line}")));
        out.push('\n');
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// `text` as one single-quoted shell word.
fn single_quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// A bound value as text: strings verbatim, everything else as its JSON form (`42`, `true`).
fn scalar_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
#[path = "render_tests.rs"]
mod tests;
