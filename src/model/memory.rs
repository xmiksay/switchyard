//! An agent's memory as the store keeps it (issue #65): files keyed by (agent slug, layer, file),
//! each with a version, and the log of their changes. Format rules and texts are
//! `agent::memory`'s.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use uuid::Uuid;

pub use crate::agent::memory::MemoryRefusal;

use super::{DraftLayer, Scope, Slug};

/// Which memory an operation reads or writes: an agent's live files, or a draft layer over them
/// (a draft run's; read-through, its own writes and tombstones kept to itself).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryView {
    pub scope: Scope,
    pub agent: Slug,
    pub layer: Option<DraftLayer>,
}

impl MemoryView {
    pub fn live(scope: Scope, agent: Slug) -> Self {
        Self {
            scope,
            agent,
            layer: None,
        }
    }

    pub fn layer_id(&self) -> Option<Uuid> {
        self.layer.map(|l| l.version)
    }
}

/// Who wrote: an agent's run, or a person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryAuthor {
    Run(Uuid),
    User(Uuid),
}

/// One memory file as stored (a tombstone has no content and no brief).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryFile {
    pub file: String,
    pub h1: Option<String>,
    pub content: Option<String>,
    pub version: i64,
    pub bytes: u64,
    pub conflict: bool,
    pub updated_at: DateTime<Utc>,
    pub updated_by_run: Option<Uuid>,
    pub updated_by_user: Option<Uuid>,
    /// The row belongs to the view's draft layer (not read through from the live files).
    pub in_layer: bool,
}

impl MemoryFile {
    pub fn deleted(&self) -> bool {
        self.content.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryEdit {
    Put(String),
    Delete,
}

/// One write of one file. `base`: the version the writer's copy came from (`None`: it created
/// the file).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryWrite {
    pub file: String,
    pub base: Option<i64>,
    pub edit: MemoryEdit,
    pub by: MemoryAuthor,
}

/// What a write did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryWriteOutcome {
    /// `content`: what was stored, when it differs from what was sent.
    Stored {
        version: i64,
        conflict: bool,
        content: Option<String>,
    },
    Deleted {
        version: i64,
    },
    Refused(MemoryRefusal),
    /// A person's write from a stale version (a person's write never merges): nothing changed.
    Stale {
        current: Option<i64>,
    },
    /// A person deleted a file that does not exist.
    Missing,
}

/// The kind of a change (`agent_memory_changes.kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MemoryChangeKind {
    Create,
    Update,
    Delete,
    /// A run wrote from a stale version: merged, or a stale delete kept the file.
    Conflict,
}

impl MemoryChangeKind {
    pub const ALL: [&'static str; 4] = ["create", "update", "delete", "conflict"];

    pub fn as_str(self) -> &'static str {
        Self::ALL[self as usize]
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "create" => Self::Create,
            "update" => Self::Update,
            "delete" => Self::Delete,
            "conflict" => Self::Conflict,
            _ => return None,
        })
    }
}

/// One logged change (`before`/`after` only when asked for).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryChange {
    pub id: i64,
    pub at: DateTime<Utc>,
    pub file: String,
    pub kind: MemoryChangeKind,
    pub version: i64,
    pub base_version: Option<i64>,
    pub by: MemoryAuthor,
    pub h1_before: Option<String>,
    pub h1_after: Option<String>,
    pub before: Option<String>,
    pub after: Option<String>,
    pub acknowledged_by: Option<Uuid>,
    pub acknowledged_at: Option<DateTime<Utc>>,
    pub layer: Option<Uuid>,
}

/// One page of a change log, filtered, sorted and cut in SQL (the list contract's
/// `agents/{slug}/memory/changes`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryChangeQuery {
    /// Empty: every kind.
    pub kinds: BTreeSet<MemoryChangeKind>,
    /// `Some(true)`: only unread changes; `Some(false)`: only acknowledged ones.
    pub unread: Option<bool>,
    /// Lower-cased; each must occur in the file name or one of the briefs.
    pub terms: Vec<String>,
    /// By file name (ties by id ascending); else by id (= time).
    pub by_file: bool,
    pub ascending: bool,
    pub offset: u64,
    pub limit: u64,
    /// Blank a draft layer's `h1_before` read through to the live file (for a reader of the
    /// layer alone); a search never matches it then.
    pub hide_live_before: bool,
}

/// At most this many ids in one acknowledgement (`{ids}`); more is `400`.
pub const MAX_ACK_IDS: usize = 500;

/// Which changes an acknowledgement marks read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryAckScope {
    Ids(Vec<i64>),
    /// Every unread change up to and including this id.
    Through(i64),
}

/// How much memory an agent holds (tombstones not counted).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemoryUsage {
    pub files: u64,
    pub bytes: u64,
}

/// An agent's unread changes and flagged files (`/api/memory/unread`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryUnread {
    pub scope: Scope,
    pub agent: Slug,
    pub unread: u64,
    pub conflicts: u64,
}

/// A live file flagged conflict (the Errors section).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryConflict {
    pub agent: Slug,
    pub file: String,
    pub updated_at: DateTime<Utc>,
    /// It holds merge markers (else it was kept over a concurrent delete, or a merge too large
    /// for one file kept only the last write).
    pub markers: bool,
}

/// The generated index (`MEMORY.md`) over `files`, tombstones left out by the caller.
pub fn index_of(files: &[MemoryFile]) -> String {
    let entries: Vec<crate::agent::memory::render::IndexEntry> = files
        .iter()
        .map(|f| crate::agent::memory::render::IndexEntry {
            file: f.file.clone(),
            h1: f.h1.clone().unwrap_or_default(),
            updated_at: f.updated_at,
            conflict: f.conflict,
            markers: f.conflict
                && f.content
                    .as_deref()
                    .is_some_and(crate::agent::memory::has_conflict_markers),
        })
        .collect();
    crate::agent::memory::render::index(&entries)
}
