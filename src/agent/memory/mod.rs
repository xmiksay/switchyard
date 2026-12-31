//! An agent's memory (issue #65): one Markdown file per memory, no front matter, kept on the
//! server across runs and sessions. The file's name is its slug (`deploy-order.md`), its first
//! line the brief (`# …`, the index's line), the rest the full text. The index `MEMORY.md` is the
//! server's ([`render::index`]) — never a memory, never written by an agent. This module is the
//! pure, agent-neutral half both sides share: the format's rules ([`valid_file`], [`parse`]), the
//! merge of two runs' concurrent writes ([`merge`]), the server-rendered texts ([`render`]) and the
//! runner's sync state ([`sync`]).
//! Where a runtime puts the files and how it hands the index to its agent is the runtime's.

pub mod merge;
pub mod render;
mod seen;
pub mod sync;

use serde::{Deserialize, Serialize};

pub use merge::{has_conflict_markers, merge};

/// Where the memory lives in an agent's workspace, relative to its root.
pub const MEMORY_DIR: &str = ".claude/memory";
/// The generated index, beside the memories.
pub const INDEX_FILE: &str = "MEMORY.md";
/// The runner's list of refused writes (a dot-file, never synced).
pub const REFUSED_FILE: &str = ".refused";
/// Rozhodnutí #65/9: conservative defaults — 10 files, 128 KiB together.
pub const DEFAULT_MAX_FILES: u32 = 10;
pub const DEFAULT_MAX_BYTES: u64 = 131_072;
/// What an agent's definition may raise them to.
pub const MAX_MAX_FILES: u32 = 100;
pub const MAX_MEMORY_BYTES: u64 = 1_048_576;
/// The most one agent's stored memory holds together: a merge is exempt from `max_bytes` but
/// never brings the total past twice it (`store::memory_write`), and `max_bytes` is at most
/// [`MAX_MEMORY_BYTES`] — so this bounds a lease's memory snapshot (the runner's frame size).
pub const MAX_STORED_BYTES: u64 = 2 * MAX_MEMORY_BYTES;
/// The longest index `MEMORY.md` ([`render::index`]): [`MAX_MAX_FILES`] entries of a 64-byte slug
/// and a brief of [`MAX_H1_CHARS`] four-byte characters, with room to spare.
pub const MAX_INDEX_BYTES: u64 = 128 * 1024;
/// The brief's longest length, in characters.
pub const MAX_H1_CHARS: usize = 150;
/// The line a merge opens its stored half with.
pub const CONFLICT_OPEN: &str = "<<<<<<< stored";

fn default_max_files() -> u32 {
    DEFAULT_MAX_FILES
}

fn default_max_bytes() -> u64 {
    DEFAULT_MAX_BYTES
}

/// An agent's memory limits (`memory` in its definition). `max_files: 0` turns memory off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryLimits {
    #[serde(default = "default_max_files")]
    pub max_files: u32,
    #[serde(default = "default_max_bytes")]
    pub max_bytes: u64,
}

impl Default for MemoryLimits {
    fn default() -> Self {
        Self {
            max_files: DEFAULT_MAX_FILES,
            max_bytes: DEFAULT_MAX_BYTES,
        }
    }
}

impl MemoryLimits {
    pub fn enabled(&self) -> bool {
        self.max_files > 0
    }

    /// The rules of a definition's limits, as messages (empty: valid).
    pub fn check(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if self.max_files > MAX_MAX_FILES {
            errors.push(format!("memory.max_files must be at most {MAX_MAX_FILES}"));
        }
        if self.max_bytes > MAX_MEMORY_BYTES {
            errors.push(format!(
                "memory.max_bytes must be at most {MAX_MEMORY_BYTES}"
            ));
        }
        if self.max_files > 0 && self.max_bytes == 0 {
            errors.push("memory.max_bytes must be positive while memory is on".into());
        }
        errors
    }
}

/// Why a memory write was refused — the wire's (`memory_ack`) and the API's reason. Its name is
/// [`MemoryRefusal::as_str`]; `Display` prints it, and serde's spelling is tested equal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryRefusal {
    BadSlug,
    BadH1,
    NotText,
    TooManyFiles,
    TooLarge,
    GeneratedIndex,
    LayerGone,
    Disabled,
    Internal,
    /// The agent was deleted while its run was writing (or never existed live).
    Gone,
}

impl MemoryRefusal {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BadSlug => "bad_slug",
            Self::BadH1 => "bad_h1",
            Self::NotText => "not_text",
            Self::TooManyFiles => "too_many_files",
            Self::TooLarge => "too_large",
            Self::GeneratedIndex => "generated_index",
            Self::LayerGone => "layer_gone",
            Self::Disabled => "disabled",
            Self::Internal => "internal",
            Self::Gone => "gone",
        }
    }

    /// What a refused write's run (or person) is told.
    pub fn message(self) -> &'static str {
        match self {
            Self::BadSlug => {
                "the file name must be <slug>.md: lowercase letters, digits, '-' and '_', at \
                 most 64, starting with a letter or digit"
            }
            Self::BadH1 => {
                "line 1 must be '# <brief>': a non-empty brief of at most 150 characters \
                 without control characters"
            }
            Self::NotText => "a memory is UTF-8 text without NUL bytes, in a regular file",
            Self::TooManyFiles => "the agent's memory holds its maximum number of files",
            Self::TooLarge => "the agent's memory would exceed its byte limit",
            Self::GeneratedIndex => "MEMORY.md is generated by the server; it is never stored",
            Self::LayerGone => {
                "the draft's memory layer is gone: the draft was decided, or another author \
                 took it over since this run started"
            }
            Self::Disabled => "memory is turned off for this agent",
            Self::Internal => "the server could not store it; try again",
            Self::Gone => "the agent was deleted; its memory went with it",
        }
    }
}

impl std::fmt::Display for MemoryRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::error::Error for MemoryRefusal {}

/// A memory's slug (its file name without `.md`): `^[a-z0-9][a-z0-9_-]{0,63}$`. The index
/// `MEMORY` is upper case, so it is never one.
pub fn valid_file(slug: &str) -> bool {
    let b = slug.as_bytes();
    let ok = |c: &u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    !b.is_empty()
        && b.len() <= 64
        && ok(&b[0])
        && b[1..].iter().all(|c| ok(c) || *c == b'-' || *c == b'_')
}

/// A memory split into its brief and its body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed<'a> {
    /// Line 1 without `# `, trimmed.
    pub h1: &'a str,
    /// Everything after line 1 (possibly empty).
    pub body: &'a str,
}

/// Checks a memory's format: line 1 is `# ` and a brief (trimmed, non-empty, at most
/// [`MAX_H1_CHARS`] characters, no control characters; a trailing `\r` is dropped).
pub fn parse(content: &str) -> Result<Parsed<'_>, MemoryRefusal> {
    if content.contains('\0') {
        return Err(MemoryRefusal::NotText);
    }
    let (line, body) = match content.split_once('\n') {
        Some((line, body)) => (line, body),
        None => (content, ""),
    };
    let line = line.strip_suffix('\r').unwrap_or(line);
    let h1 = line
        .strip_prefix("# ")
        .map(str::trim)
        .ok_or(MemoryRefusal::BadH1)?;
    if h1.is_empty() || h1.chars().count() > MAX_H1_CHARS || h1.chars().any(char::is_control) {
        return Err(MemoryRefusal::BadH1);
    }
    Ok(Parsed { h1, body })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs() {
        for ok in ["a", "0", "deploy-order", "a_b-c9", &"a".repeat(64)] {
            assert!(valid_file(ok), "{ok}");
        }
        for bad in [
            "",
            "-a",
            "_a",
            "A",
            "MEMORY",
            "a.md",
            "a/b",
            "a b",
            "ä",
            &"a".repeat(65),
        ] {
            assert!(!valid_file(bad), "{bad}");
        }
    }

    #[test]
    fn briefs() {
        let p = parse("# Run migrations first\nbody\nmore").unwrap();
        assert_eq!((p.h1, p.body), ("Run migrations first", "body\nmore"));
        assert_eq!(parse("# only").unwrap().body, "");
        assert_eq!(parse("#  padded  \r\nx").unwrap().h1, "padded");
        let at_limit = format!("# {}", "é".repeat(MAX_H1_CHARS));
        assert!(parse(&at_limit).is_ok(), "counted in characters");
        let over = format!("# {}", "a".repeat(MAX_H1_CHARS + 1));
        for bad in [
            "",
            "no heading",
            "#no space",
            "## second level",
            "# ",
            "#    \nbody",
            "\n# late",
            "# tab\there",
            over.as_str(),
        ] {
            assert_eq!(parse(bad), Err(MemoryRefusal::BadH1), "{bad:?}");
        }
        assert_eq!(parse("# a\nnul\0"), Err(MemoryRefusal::NotText));
    }

    #[test]
    fn limits_and_refusals() {
        assert_eq!(MemoryLimits::default().check(), Vec::<String>::new());
        let off = MemoryLimits {
            max_files: 0,
            max_bytes: 0,
        };
        assert!(off.check().is_empty() && !off.enabled());
        let too_many = MemoryLimits {
            max_files: 101,
            max_bytes: 1,
        };
        assert_eq!(too_many.check().len(), 1);
        let too_big = MemoryLimits {
            max_files: 1,
            max_bytes: MAX_MEMORY_BYTES + 1,
        };
        assert_eq!(too_big.check().len(), 1);
        let parsed: MemoryLimits = serde_json::from_str("{}").unwrap();
        assert_eq!(parsed, MemoryLimits::default());
        assert!(serde_json::from_str::<MemoryLimits>(r#"{"x":1}"#).is_err());
        assert_eq!(
            serde_json::to_string(&MemoryRefusal::TooManyFiles).unwrap(),
            r#""too_many_files""#
        );
        assert_eq!(MemoryRefusal::GeneratedIndex.to_string(), "generated_index");
        use MemoryRefusal::*;
        for r in [
            BadSlug,
            BadH1,
            NotText,
            TooManyFiles,
            TooLarge,
            GeneratedIndex,
            LayerGone,
            Disabled,
            Internal,
            Gone,
        ] {
            let wire = serde_json::to_value(r).unwrap();
            assert_eq!(wire, serde_json::json!(r.as_str()), "{r:?}");
        }
    }
}
