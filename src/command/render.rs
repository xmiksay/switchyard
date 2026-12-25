//! Caller arguments to the exact argv (T2) — one pure function shared by the argv preview, the
//! test run and every real run, so what a human previews is what runs.
//!
//! A value only ever fills its own element: it is never split on whitespace and never reaches a
//! shell. A `string_array` that is a whole element expands to one element per item. An element
//! naming an optional param with no value (and no default) is dropped (`--limit={n}` is the
//! shape that makes that useful). A value is refused when it holds NUL, fails its `pattern`, or —
//! unless its param allows it — would start its element with `-`.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;

use crate::model::{CommandDef, CommandParam, command_limits as limits};
use crate::schema::{ValidationError, bind_args, omit_null_optionals};

use super::template::{Segment, parse_element};

/// Why arguments cannot become an argv. Model-visible: names the param, never echoes a value.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize)]
#[serde(tag = "error", rename_all = "snake_case")]
pub enum ArgError {
    #[error(transparent)]
    Args(#[from] ValidationError),
    #[error("parameter {param:?}: a value may not start with `-`")]
    LeadingDash { param: String },
    #[error("parameter {param:?}: the value does not match its pattern")]
    Pattern { param: String },
    #[error("parameter {param:?}: the value contains NUL")]
    Nul { param: String },
    #[error("the rendered argv exceeds {max_elements} elements or {max_bytes} bytes")]
    TooLarge {
        max_elements: usize,
        max_bytes: usize,
    },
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
            | ArgError::LeadingDash { param }
            | ArgError::Pattern { param }
            | ArgError::Nul { param } => Some(param),
            _ => None,
        }
    }
}

/// Renders `def`'s argv for `args` (a JSON object).
pub fn render(def: &CommandDef, args: &Value) -> Result<Vec<String>, ArgError> {
    let params = def.plain_params();
    let bound = bind_args(&params, &omit_null_optionals(&params, args))?;
    let by_name: BTreeMap<&str, &CommandParam> = def
        .params
        .iter()
        .map(|p| (p.param.name.as_str(), p))
        .collect();

    let mut argv = Vec::with_capacity(def.argv.len());
    let Some(program) = def.argv.first() else {
        return Err(ArgError::Definition {
            message: "argv names no program".to_owned(),
        });
    };
    argv.push(program.clone());
    'elements: for element in def.argv.iter().skip(1) {
        let segments =
            parse_element(element).map_err(|message| ArgError::Definition { message })?;
        // A whole-element string_array expands into one element per item.
        if let [Segment::Param(name)] = segments.as_slice()
            && let Some(Value::Array(items)) = bound.get(name)
        {
            let p = param(&by_name, name)?;
            for item in items {
                let text = scalar_text(item);
                check_value(p, &text, true)?;
                argv.push(text);
            }
            continue;
        }
        let mut out = String::new();
        for seg in &segments {
            match seg {
                Segment::Literal(text) => out.push_str(text),
                Segment::Param(name) => {
                    let p = param(&by_name, name)?;
                    let Some(value) = bound.get(name) else {
                        continue 'elements;
                    };
                    let text = scalar_text(value);
                    // Leading by what was rendered, not by position: `{a}{b}` with `a = ""` puts
                    // `b` first.
                    check_value(p, &text, out.is_empty())?;
                    out.push_str(&text);
                }
            }
        }
        argv.push(out);
    }

    let bytes: usize = argv.iter().map(|a| a.len() + 1).sum();
    if argv.len() > limits::MAX_ARGV_ELEMENTS || bytes > limits::MAX_ARGV_BYTES {
        return Err(ArgError::TooLarge {
            max_elements: limits::MAX_ARGV_ELEMENTS,
            max_bytes: limits::MAX_ARGV_BYTES,
        });
    }
    Ok(argv)
}

fn param<'a>(
    by_name: &BTreeMap<&str, &'a CommandParam>,
    name: &str,
) -> Result<&'a CommandParam, ArgError> {
    by_name
        .get(name)
        .copied()
        .ok_or_else(|| ArgError::Definition {
            message: format!("{{{name}}} is not a param"),
        })
}

/// A bound value as argv text: strings verbatim, everything else as its JSON form (`42`, `true`).
fn scalar_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// `leading`: the value starts its element, so a leading `-` would make it an option.
fn check_value(p: &CommandParam, text: &str, leading: bool) -> Result<(), ArgError> {
    let param = || p.param.name.clone();
    if text.contains('\0') {
        return Err(ArgError::Nul { param: param() });
    }
    if leading && !p.allow_dash && text.starts_with('-') {
        return Err(ArgError::LeadingDash { param: param() });
    }
    if let Some(pattern) = &p.pattern {
        let full =
            regex::Regex::new(&format!("^(?:{pattern})$")).map_err(|e| ArgError::Definition {
                message: format!("param {:?} pattern: {e}", p.param.name),
            })?;
        if !full.is_match(text) {
            return Err(ArgError::Pattern { param: param() });
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "render_tests.rs"]
mod tests;
