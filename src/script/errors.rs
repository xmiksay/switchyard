//! The model-visible shape of anything that stops a script cold: a syntax error, an uncaught
//! runtime error, a budget/limit termination, or a panic escaping the blocking task.
//! `thiserror`, never `anyhow` — this is the crate's own standard for anything that can reach a
//! tool-call caller, and a `String` context could smuggle a URL or a response fragment.
//!
//! Rune reports positions as byte spans; [`ScriptFailure::at_offset`] turns one into a 1-based
//! line and a 1-based column counted in characters, never bytes.

use serde::Serialize;
use thiserror::Error;

use crate::schema::ValidationError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptFailureKind {
    /// The source failed to compile.
    Compile,
    /// A VM error during evaluation (a type error, a missing field, `panic!`) or a top-level
    /// `Err(..)` the script returned, e.g. by `?` on a failed `api()` call.
    Runtime,
    /// A limit stopped the run: the instruction budget, the memory limit, or the wall-clock
    /// deadline (checked by the watchdog and again by the bridge before every host call). A
    /// script cannot intercept any of these — Rune has no `catch` for VM errors.
    Terminated,
    /// The blocking task panicked instead of returning. Converted here rather than allowed to
    /// take the process down with it.
    Panic,
}

/// A source line with a `^` caret under the offending column — present only when a position
/// inside the script's own source is known.
#[derive(Debug, Clone, Serialize, Error)]
#[error("{kind:?}: {message}")]
pub struct ScriptFailure {
    pub kind: ScriptFailureKind,
    pub message: String,
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub snippet: Option<String>,
}

impl ScriptFailure {
    pub fn panic(message: impl Into<String>) -> Self {
        Self::bare(ScriptFailureKind::Panic, message)
    }

    pub fn terminated(message: impl Into<String>) -> Self {
        Self::bare(ScriptFailureKind::Terminated, message)
    }

    /// A runtime failure with no meaningful source position — binding parameters, marshalling the
    /// return value, or a script returning `Err(..)` from its top level.
    pub fn runtime(message: impl Into<String>) -> Self {
        Self::bare(ScriptFailureKind::Runtime, message)
    }

    fn bare(kind: ScriptFailureKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            line: None,
            column: None,
            snippet: None,
        }
    }

    /// A failure located at byte `offset` of the script's own `source` (not the compiled text,
    /// which carries the parameter prelude — `engine` subtracts that before calling this). An
    /// offset past the end or inside a multi-byte character yields no position rather than a
    /// panic.
    pub fn at_offset(
        source: &str,
        kind: ScriptFailureKind,
        message: impl Into<String>,
        offset: Option<usize>,
    ) -> Self {
        let mut failure = Self::bare(kind, message);
        let Some(before) = offset.and_then(|o| source.get(..o)) else {
            return failure;
        };
        let line = before.matches('\n').count() + 1;
        let line_start = before.rfind('\n').map_or(0, |i| i + 1);
        let column = before[line_start..].chars().count() + 1;
        failure.line = Some(line);
        failure.column = Some(column);
        failure.snippet = snippet_with_caret(source, line, column);
        failure
    }
}

fn snippet_with_caret(source: &str, line: usize, column: usize) -> Option<String> {
    let text = source.lines().nth(line.checked_sub(1)?)?;
    let caret_col = column.saturating_sub(1).min(text.chars().count());
    let caret = format!("{}^", " ".repeat(caret_col));
    Some(format!("{text}\n{caret}"))
}

/// What [`super::run_script`] hands back on failure: a caller-side argument mismatch (the script
/// was invoked with arguments its own declared params reject) is a different problem from the
/// script itself misbehaving, so it stays a distinct variant rather than getting folded into
/// [`ScriptFailure`].
#[derive(Debug, Clone, Serialize, Error)]
#[serde(tag = "error", rename_all = "snake_case")]
pub enum RunScriptError {
    #[error("arguments: {0}")]
    Args(#[from] ValidationError),
    #[error(transparent)]
    Script(#[from] ScriptFailure),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offset_maps_to_line_column_and_caret() {
        let source = "let x = 1;\napi(\"bogus\", #{});\n";
        let offset = source.find("(\"bogus").unwrap();
        let f = ScriptFailure::at_offset(source, ScriptFailureKind::Runtime, "boom", Some(offset));
        assert_eq!((f.line, f.column), (Some(2), Some(4)));
        assert_eq!(f.snippet.unwrap(), "api(\"bogus\", #{});\n   ^");
    }

    #[test]
    fn columns_count_characters_not_bytes() {
        let source = "\"é\" + x";
        let offset = source.find('x').unwrap();
        let f = ScriptFailure::at_offset(source, ScriptFailureKind::Runtime, "x", Some(offset));
        assert_eq!(f.column, Some(7));
    }

    #[test]
    fn an_offset_out_of_range_or_inside_a_char_yields_no_position() {
        let f = ScriptFailure::at_offset("é", ScriptFailureKind::Runtime, "x", Some(1));
        assert_eq!(f.line, None);
        let f = ScriptFailure::at_offset("a", ScriptFailureKind::Runtime, "x", Some(99));
        assert_eq!(f.snippet, None);
    }

    #[test]
    fn bare_constructors_carry_no_position() {
        let f = ScriptFailure::terminated("budget exceeded: wall_clock");
        assert_eq!(f.kind, ScriptFailureKind::Terminated);
        assert_eq!(f.line, None);
        assert_eq!(ScriptFailure::panic("x").kind, ScriptFailureKind::Panic);
    }
}
