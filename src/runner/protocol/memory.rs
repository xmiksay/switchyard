//! Protocol v5 (issue #65): an agent's memory. The lease's `AgentJob.memory` carries the memory as
//! of the run's start ([`MemoryJob`]); the runner sends each change of a memory file up as a
//! `memory` frame ([`MemorySync`], never dropped) and the server answers each, in order, with a
//! `memory_ack` ([`MemoryAck`]). Synchronization is up only: the one write down is an ack's
//! `content`, when what the server stored differs from what was sent (a merge, masking).
//!
//! Every type here holds memory text, which may hold anything an agent wrote: its `Debug` prints
//! sizes, never the text.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

pub use crate::agent::memory::MemoryRefusal;

/// The memory a run starts with. `None` on the job: memory is off.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryJob {
    /// File slug (no `.md`) → its stored version and content (masked).
    pub files: BTreeMap<String, MemoryFileJob>,
    /// `MEMORY.md`, rendered by the server.
    pub index: String,
    /// The format's instruction, agent-neutral; the runtime places it.
    pub instruction: String,
    /// The runner pre-checks these; the server decides.
    pub max_files: u32,
    pub max_bytes: u64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryFileJob {
    pub version: i64,
    pub content: String,
}

/// One change of one memory file, as the runner saw it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemorySync {
    /// Per lease, increasing; the ack names it.
    pub seq: u64,
    /// The file's slug (no `.md`).
    pub file: String,
    /// The version the runner's copy came from; `None` for a file it created.
    pub base: Option<i64>,
    pub change: MemoryChange,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum MemoryChange {
    Put { content: String },
    Delete,
}

/// The server's answer to one [`MemorySync`].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryAck {
    pub seq: u64,
    pub file: String,
    pub outcome: MemoryOutcome,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum MemoryOutcome {
    /// Stored as `version`. `content`: what was stored, when it differs from what was sent (a
    /// merge, masking, a stale delete kept) — the runner writes it back to its file.
    Stored {
        version: i64,
        conflict: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content: Option<String>,
    },
    /// A tombstone at `version`.
    Deleted { version: i64 },
    Refused {
        reason: MemoryRefusal,
        message: String,
    },
}

impl MemoryChange {
    pub fn op(&self) -> &'static str {
        match self {
            Self::Put { .. } => "put",
            Self::Delete => "delete",
        }
    }
}

impl fmt::Debug for MemoryJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoryJob")
            .field("files", &self.files)
            .field("index", &format_args!("<{} bytes>", self.index.len()))
            .field(
                "instruction",
                &format_args!("<{} bytes>", self.instruction.len()),
            )
            .field("max_files", &self.max_files)
            .field("max_bytes", &self.max_bytes)
            .finish()
    }
}

impl fmt::Debug for MemoryFileJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "v{} <{} bytes>", self.version, self.content.len())
    }
}

impl fmt::Debug for MemoryChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Put { content } => write!(f, "Put <{} bytes>", content.len()),
            Self::Delete => f.write_str("Delete"),
        }
    }
}

impl fmt::Debug for MemorySync {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemorySync")
            .field("seq", &self.seq)
            .field("file", &self.file)
            .field("base", &self.base)
            .field("change", &self.change)
            .finish()
    }
}

impl fmt::Debug for MemoryOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stored {
                version,
                conflict,
                content,
            } => f
                .debug_struct("Stored")
                .field("version", version)
                .field("conflict", conflict)
                .field(
                    "content",
                    &content.as_ref().map(|c| format!("<{} bytes>", c.len())),
                )
                .finish(),
            Self::Deleted { version } => {
                f.debug_struct("Deleted").field("version", version).finish()
            }
            // The message is the server's own text, never the memory's.
            Self::Refused { reason, message } => f
                .debug_struct("Refused")
                .field("reason", reason)
                .field("message", message)
                .finish(),
        }
    }
}

impl fmt::Debug for MemoryAck {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoryAck")
            .field("seq", &self.seq)
            .field("file", &self.file)
            .field("outcome", &self.outcome)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::protocol::{RunnerFrame, ServerFrame};

    const SECRET: &str = "memory-body-text";

    fn sync(change: MemoryChange) -> MemorySync {
        MemorySync {
            seq: 3,
            file: "notes".into(),
            base: Some(2),
            change,
        }
    }

    #[test]
    fn frames_round_trip_and_refuse_unknown_fields() {
        let lease = uuid::Uuid::nil();
        for change in [
            MemoryChange::Put {
                content: format!("# n\n{SECRET}"),
            },
            MemoryChange::Delete,
        ] {
            let f = RunnerFrame::Memory {
                lease,
                sync: sync(change),
            };
            let text = serde_json::to_string(&f).unwrap();
            assert_eq!(serde_json::from_str::<RunnerFrame>(&text).unwrap(), f);
        }
        let text = serde_json::to_string(&sync(MemoryChange::Delete)).unwrap();
        assert_eq!(
            text,
            r#"{"seq":3,"file":"notes","base":2,"change":{"op":"delete"}}"#
        );
        for outcome in [
            MemoryOutcome::Stored {
                version: 4,
                conflict: true,
                content: Some(SECRET.into()),
            },
            MemoryOutcome::Stored {
                version: 4,
                conflict: false,
                content: None,
            },
            MemoryOutcome::Deleted { version: 5 },
            MemoryOutcome::Refused {
                reason: MemoryRefusal::BadH1,
                message: "m".into(),
            },
        ] {
            let f = ServerFrame::MemoryAck {
                lease,
                ack: MemoryAck {
                    seq: 1,
                    file: "notes".into(),
                    outcome,
                },
            };
            let text = serde_json::to_string(&f).unwrap();
            assert_eq!(serde_json::from_str::<ServerFrame>(&text).unwrap(), f);
            assert_eq!(f.kind(), "memory_ack");
        }
        assert!(
            serde_json::from_str::<MemorySync>(
                r#"{"seq":1,"file":"a","base":null,"change":{"op":"delete"},"x":1}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<MemorySync>(
                r#"{"seq":1,"file":"a","base":null,"change":{"op":"rename"}}"#
            )
            .is_err()
        );
        let job = MemoryJob {
            files: BTreeMap::from([(
                "a".into(),
                MemoryFileJob {
                    version: 1,
                    content: "# a".into(),
                },
            )]),
            index: "i".into(),
            instruction: "x".into(),
            max_files: 10,
            max_bytes: 100,
        };
        let text = serde_json::to_string(&job).unwrap();
        assert_eq!(serde_json::from_str::<MemoryJob>(&text).unwrap(), job);
    }

    #[test]
    fn debug_never_prints_memory_text() {
        let lease = uuid::Uuid::nil();
        let up = RunnerFrame::Memory {
            lease,
            sync: sync(MemoryChange::Put {
                content: SECRET.into(),
            }),
        };
        let down = ServerFrame::MemoryAck {
            lease,
            ack: MemoryAck {
                seq: 3,
                file: "notes".into(),
                outcome: MemoryOutcome::Stored {
                    version: 2,
                    conflict: true,
                    content: Some(SECRET.into()),
                },
            },
        };
        let job = MemoryJob {
            files: BTreeMap::from([(
                "notes".into(),
                MemoryFileJob {
                    version: 1,
                    content: SECRET.into(),
                },
            )]),
            index: SECRET.into(),
            instruction: SECRET.into(),
            max_files: 1,
            max_bytes: 1,
        };
        for text in [format!("{up:?}"), format!("{down:?}"), format!("{job:?}")] {
            assert!(!text.contains(SECRET), "{text}");
        }
        assert!(format!("{up:?}").contains("notes") && format!("{up:?}").contains("Put <16"));
        assert!(format!("{down:?}").contains(&lease.to_string()));
    }
}
