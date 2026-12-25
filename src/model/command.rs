//! A command (roadmap Fáze 4): a program the server runs as a tool — an argv template without a
//! shell, typed parameters, a static environment plus `env_from` credentials, and mandatory
//! limits. Pure data: rendering an argv is `command::render`, running it is `exec`.
//!
//! **Every command is a write** (Rozhodnutí 4/O3): there is no `access` field. A run marks its
//! first write before the process is spawned, and an endpoint with a `read` write ceiling never
//! exposes a command.

use std::collections::BTreeMap;
use std::time::Duration;

use super::Scope;
use super::param::Param;
use super::slug::Slug;

/// One command parameter: the shared [`Param`] (always `ParamLocation::Local`, never `fixed`)
/// plus the two argv-specific rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandParam {
    pub param: Param,
    /// A value that would start an argv element with `-` is refused unless this is set — a
    /// caller must never be able to turn an operand into an option.
    pub allow_dash: bool,
    /// A regular expression every value (each item of a `string_array`) must match in full.
    pub pattern: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandDef {
    /// Only the space today: a personal command needs a runner (Fáze 6). The column exists so
    /// that phase adds no migration.
    pub scope: Scope,
    pub slug: Slug,
    pub description: Option<String>,
    /// `argv[0]` is a literal absolute path; every other element is a literal or text with
    /// `{param}` placeholders (`command::template`).
    pub argv: Vec<String>,
    pub params: Vec<CommandParam>,
    /// Static environment. Not a secret: versioned and shown in every diff.
    pub env: BTreeMap<String, String>,
    /// Variable -> instance (`token` or `app` authorization) whose raw credential it receives.
    pub env_from: BTreeMap<String, Slug>,
    pub max_duration: Duration,
    /// How long a run may wait for a free slot (`SY_MAX_COMMANDS`) before it is `expired`.
    pub queue_ttl: Duration,
    /// Per stream (stdout, stderr), after masking.
    pub max_output_bytes: u32,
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
    /// argv elements after every `string_array` is expanded.
    pub const MAX_ARGV_ELEMENTS: usize = 64;
    /// Total argv bytes after rendering.
    pub const MAX_ARGV_BYTES: usize = 128 * 1024;
}
