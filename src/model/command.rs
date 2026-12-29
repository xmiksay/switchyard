//! A command (roadmap Fáze 4, reshaped in Fáze 6/O1): a GitLab-CI-like list of shell lines a
//! runner executes as one `/bin/sh -e` script — typed parameters reach it only as environment
//! variables, never as text — plus a static environment, the scope variables it names (`vars`,
//! Fáze 12: secrets of its own scope), the runners it may run on, and mandatory limits. Pure data: rendering is `command::render`, running it is
//! `exec` (on a runner, never on the server).
//!
//! Fáze 7 added `setup` steps, a mandatory `output_schema` for the value written to
//! `$SY_RESULT` (strict JSON), and declared `state` keys.
//!
//! A command **declares** its access (issue #52; before it, every command was a write): an
//! endpoint with a `read` write ceiling lists only a `read` one, and a `read` script runs only a
//! `read` one. A run still marks its first write before the job is handed to a runner, whatever
//! the declaration — a delivery retry never repeats a shell job.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use super::Scope;
use super::api_call::Access;
use super::param::Param;
use super::runner::RunnerSelector;
use super::setup::{SetupStep, StateDecl};
use super::slug::Slug;

/// One command parameter: the shared [`Param`] (always `ParamLocation::Local`, never `fixed`)
/// plus a `pattern`. Its value reaches the script as the environment variable of its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandParam {
    pub param: Param,
    /// A regular expression every value (each item of a `string_array`) must match in full.
    pub pattern: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandDef {
    /// The space (versioned, approved) or one user's personal space (runs only on that user's
    /// own runners).
    pub scope: Scope,
    pub slug: Slug,
    pub description: Option<String>,
    /// Shell lines, run in order as one `/bin/sh -e` script: variables and `cd` carry over, the
    /// first failing line ends the job with its exit code.
    pub script: Vec<String>,
    pub params: Vec<CommandParam>,
    /// Static environment. Not a secret: versioned and shown in every diff.
    pub env: BTreeMap<String, String>,
    /// Scope variables (Fáze 12) the process receives, by name: of the command's own scope,
    /// each a secret its output is masked against. Only names — versioned and in every diff.
    pub vars: BTreeSet<String>,
    /// Which runners may run it (mandatory, Rozhodnutí 6/O1).
    pub runner: RunnerSelector,
    pub max_duration: Duration,
    /// How long a run may wait for a runner before it is `expired`.
    pub queue_ttl: Duration,
    /// Per stream (stdout, stderr), after masking; also `$SY_RESULT` and `$SY_STATE`.
    pub max_output_bytes: u32,
    /// Steps the runner runs in the workspace first (Fáze 7).
    pub setup: Vec<SetupStep>,
    /// JSON Schema of the result, `$SY_RESULT` (Rozhodnutí 7/Q7; `{}`: anything, `null` when
    /// nothing was written).
    pub output_schema: serde_json::Value,
    /// State keys the script reads (as variables) and writes (through `$SY_STATE`).
    pub state: StateDecl,
    /// Its declared access (issue #52), vouched for by the approver who reads the shell.
    pub access: Access,
}

impl CommandDef {
    /// The plain params, in declaration order.
    pub fn plain_params(&self) -> Vec<Param> {
        self.params.iter().map(|p| p.param.clone()).collect()
    }
}

/// The bounds a definition's limits must lie in (checked on every write, and by the database).
pub mod limits {
    use std::time::Duration;

    pub const MIN_DURATION: Duration = Duration::from_secs(1);
    pub const MAX_DURATION: Duration = Duration::from_secs(86_400);
    pub const MAX_QUEUE_TTL: Duration = Duration::from_secs(3_600);
    pub const MIN_OUTPUT_BYTES: u32 = 1024;
    pub const MAX_OUTPUT_BYTES: u32 = 16 * 1024 * 1024;
    /// Lines of a script.
    pub const MAX_SCRIPT_LINES: usize = 200;
    /// Bytes of one script line.
    pub const MAX_LINE_BYTES: usize = 4096;
    /// Bytes of every parameter value together, as environment text.
    pub const MAX_ARG_BYTES: usize = 128 * 1024;
}
