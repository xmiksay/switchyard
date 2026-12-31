//! Protocol v5 between the server and a runner daemon (roadmap Fáze 6, 7, 8, `docs/runners.md`):
//! JSON text frames over one WebSocket (`GET /runner/connect`, the runner's token in the
//! `Authorization` header). Pure (serde, no I/O); both sides share it. An unknown frame type or
//! field is a protocol error. v2 (Fáze 7) moved the process into a `lease`'s `setup` + `main`
//! ([`job`]), added the `agent` stream and `finish`'s `result`, `state`, `agent` and
//! `setup_failed`. v3 (Fáze 8) added sessions: a lease's `agent.session`, the `input` frame (one
//! message for the process's stdin), the `turn` frame (a turn ended) and the `chat` stream; the
//! `input` stream is the server's own. v4 (issue #51) added the `setup` frame: how each setup step
//! ended and the commit a `checkout` left in `HEAD`. v5 (issue #65) added an agent's memory: a
//! lease's `agent.memory`, the `memory` frame up and the `memory_ack` frame down ([`memory`]). An
//! older `hello` gets `protocol_unsupported`.

pub mod job;
pub mod memory;

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::agent::memory as agent_memory;
use crate::exec::Stream;

pub const PROTOCOL: u32 = 5;

pub use job::{
    AgentJob, AgentReport, COMPARED_SUBTYPES, JobMain, JobResult, SUBTYPE_MAX_BUDGET,
    SUBTYPE_MAX_TURNS, SUBTYPE_SUCCESS, SY_SERVER_PREFIX, SessionJob, SetupReport, SetupStep,
    StreamResult, TurnReport,
};
pub use memory::{
    MemoryAck, MemoryChange, MemoryFileJob, MemoryJob, MemoryOutcome, MemoryRefusal, MemorySync,
};

/// Runner → server.
// A wire frame lives for one send; boxing its big variant would only add noise to every match.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RunnerFrame {
    Hello {
        protocol: u32,
        runner_version: String,
        hostname: String,
        capacity: u32,
        /// Leases this runner still runs (after a reconnect).
        #[serde(default)]
        leases: BTreeSet<Uuid>,
    },
    Heartbeat {
        leases: BTreeSet<Uuid>,
    },
    /// The lease's process is starting.
    Started {
        lease: Uuid,
    },
    /// One line of output, masked by the runner, at most 4 KiB.
    Event {
        lease: Uuid,
        seq: u64,
        stream: Stream,
        line: String,
    },
    /// One setup step ended (v4): never dropped, like `started` and `finish`.
    Setup {
        lease: Uuid,
        report: SetupReport,
    },
    Finish {
        lease: Uuid,
        result: JobResult,
    },
    /// A session's turn ended (Fáze 8).
    Turn {
        lease: Uuid,
        report: TurnReport,
    },
    /// A memory file changed (v5, issue #65): never dropped; answered by one `memory_ack`.
    Memory {
        lease: Uuid,
        sync: MemorySync,
    },
    /// Asks for a fresh runner token (sliding expiry, Rozhodnutí 6/O3).
    TokenRefresh {},
    /// The token of the last `token` frame is stored; the old one may go.
    TokenAck {},
}

/// Server → runner.
// A wire frame lives for one send; boxing its big variant would only add noise to every match.
#[allow(clippy::large_enum_variant)]
/// `Debug` is hand-written and prints the frame's kind, its lease, a `welcome`'s runner id and an
/// `error`'s code and message — nothing else: a `lease` frame carries the job's credentials and a
/// `token` frame the runner's new token (#61).
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ServerFrame {
    Welcome {
        runner_id: Uuid,
        name: String,
        scope: String,
        labels: BTreeSet<String>,
        heartbeat_ms: u64,
        lease_ttl_ms: u64,
        max_message_bytes: u64,
        token_expires_at: Option<DateTime<Utc>>,
        /// The token's sliding lifetime: past half of it, the runner asks for a fresh one.
        token_ttl_ms: u64,
    },
    /// A job. The only frame a credential travels in (I4): the `env` maps of `setup` and `main`
    /// hold the credentials, `mask` names the variables (across all of them) the output must
    /// never show. `max_duration_ms` covers setup and main together.
    Lease {
        lease: Uuid,
        run_id: Uuid,
        /// The command's or agent's slug.
        name: String,
        #[serde(default)]
        setup: Vec<SetupStep>,
        main: JobMain,
        mask: BTreeSet<String>,
        max_duration_ms: u64,
        max_output_bytes: u64,
        /// The k8s Job's image (Fáze 9): only the k8s pool's launcher reads it; a daemon refuses
        /// a lease that has one. Absent for a daemon, so its frames are unchanged.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<String>,
    },
    /// Stop the lease's process (Stop, the server's watchdog, revocation, an unknown lease).
    Cancel { lease: Uuid },
    /// One message for a session process's stdin (Fáze 8). Never a credential; never logged.
    Input { lease: Uuid, seq: u64, text: String },
    /// The answer to one `memory` frame of the lease, in their order (v5, issue #65).
    MemoryAck { lease: Uuid, ack: MemoryAck },
    Token {
        token: String,
        expires_at: Option<DateTime<Utc>>,
    },
    Error {
        code: ErrorCode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lease: Option<Uuid>,
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    UnknownLease,
    ProtocolUnsupported,
    AlreadyConnected,
    BadFrame,
    Revoked,
}

impl ServerFrame {
    /// The frame's type, for logs — never log a frame itself: a lease holds credentials.
    pub fn kind(&self) -> &'static str {
        match self {
            ServerFrame::Welcome { .. } => "welcome",
            ServerFrame::Lease { .. } => "lease",
            ServerFrame::Cancel { .. } => "cancel",
            ServerFrame::Input { .. } => "input",
            ServerFrame::MemoryAck { .. } => "memory_ack",
            ServerFrame::Token { .. } => "token",
            ServerFrame::Error { .. } => "error",
        }
    }
}

impl std::fmt::Debug for ServerFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut out = f.debug_struct("ServerFrame");
        out.field("kind", &self.kind());
        match self {
            ServerFrame::Lease { lease, .. }
            | ServerFrame::Cancel { lease }
            | ServerFrame::Input { lease, .. }
            | ServerFrame::MemoryAck { lease, .. } => {
                out.field("lease", lease);
            }
            ServerFrame::Error {
                code,
                lease,
                message,
            } => {
                out.field("code", code);
                if let Some(lease) = lease {
                    out.field("lease", lease);
                }
                out.field("message", message);
            }
            ServerFrame::Welcome { runner_id, .. } => {
                out.field("runner_id", runner_id);
            }
            ServerFrame::Token { .. } => {}
        }
        out.finish_non_exhaustive()
    }
}

impl RunnerFrame {
    pub fn kind(&self) -> &'static str {
        match self {
            RunnerFrame::Hello { .. } => "hello",
            RunnerFrame::Heartbeat { .. } => "heartbeat",
            RunnerFrame::Started { .. } => "started",
            RunnerFrame::Event { .. } => "event",
            RunnerFrame::Setup { .. } => "setup",
            RunnerFrame::Finish { .. } => "finish",
            RunnerFrame::Turn { .. } => "turn",
            RunnerFrame::Memory { .. } => "memory",
            RunnerFrame::TokenRefresh {} => "token_refresh",
            RunnerFrame::TokenAck {} => "token_ack",
        }
    }

    /// The lease a frame is about, if any.
    pub fn lease(&self) -> Option<Uuid> {
        match self {
            RunnerFrame::Started { lease }
            | RunnerFrame::Event { lease, .. }
            | RunnerFrame::Setup { lease, .. }
            | RunnerFrame::Finish { lease, .. }
            | RunnerFrame::Turn { lease, .. }
            | RunnerFrame::Memory { lease, .. } => Some(*lease),
            _ => None,
        }
    }
}

/// The largest frame either side accepts for a job of `max_output_bytes` per stream: room for
/// lossy UTF-8 and JSON escaping of both streams, `$SY_RESULT`, `$SY_STATE` and the agent's
/// report, plus a lease's rendered agent files (at most [`MAX_AGENT_FILES_BYTES`]) and memory
/// ([`MEMORY_FRAME_BYTES`]).
pub fn max_message_bytes(max_output_bytes: u64) -> u64 {
    64 * 1024 + 2 * MAX_AGENT_FILES_BYTES + MEMORY_FRAME_BYTES + 30 * max_output_bytes
}

/// The memory a frame may carry (issue #65), JSON-escaped: a lease's snapshot and its index (at
/// most [`agent_memory::MAX_INDEX_BYTES`]), or one sync or ack (one file, at most
/// [`agent_memory::MAX_MEMORY_BYTES`]) — summed, as a bound over every frame. A snapshot holds at
/// most [`agent_memory::MAX_STORED_BYTES`], a merge's excess included — twice that for a draft
/// layer, whose own files and the live ones it reads through to are each bounded on their own.
/// JSON escapes a control character as `\u00XX`, six bytes for one, so the text counts six times.
pub const MEMORY_FRAME_BYTES: u64 = 6
    * (2 * agent_memory::MAX_STORED_BYTES
        + agent_memory::MAX_INDEX_BYTES
        + 2 * agent_memory::MAX_MEMORY_BYTES);

/// The most a lease's agent `files` may hold together.
pub const MAX_AGENT_FILES_BYTES: u64 = 2 * 1024 * 1024;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        let lease = Uuid::new_v4();
        let frames = vec![
            RunnerFrame::Hello {
                protocol: PROTOCOL,
                runner_version: "0.2.0".into(),
                hostname: "h".into(),
                capacity: 2,
                leases: BTreeSet::from([lease]),
            },
            RunnerFrame::Event {
                lease,
                seq: 3,
                stream: Stream::Stderr,
                line: "x".into(),
            },
            RunnerFrame::Setup {
                lease,
                report: SetupReport {
                    step: 0,
                    exit_code: Some(0),
                    timed_out: false,
                    duration_ms: 3,
                    commit: Some("c".repeat(40)),
                },
            },
            RunnerFrame::Finish {
                lease,
                result: JobResult::SpawnFailed {
                    message: "no".into(),
                },
            },
            RunnerFrame::Turn {
                lease,
                report: TurnReport {
                    turn: 2,
                    cost_usd: Some(0.02),
                    ..TurnReport::default()
                },
            },
            RunnerFrame::TokenRefresh {},
        ];
        for f in frames {
            let text = serde_json::to_string(&f).unwrap();
            assert_eq!(serde_json::from_str::<RunnerFrame>(&text).unwrap(), f);
        }
        let text = serde_json::to_string(&ServerFrame::Cancel { lease }).unwrap();
        assert_eq!(text, format!(r#"{{"type":"cancel","lease":"{lease}"}}"#));
        let input = ServerFrame::Input {
            lease,
            seq: 1,
            text: "hi".into(),
        };
        let text = serde_json::to_string(&input).unwrap();
        assert_eq!(serde_json::from_str::<ServerFrame>(&text).unwrap(), input);
        assert_eq!(input.kind(), "input");
        assert_eq!(PROTOCOL, 5, "v5: agent memory (issue #65)");
    }

    #[test]
    fn server_frame_debug_prints_no_credential() {
        let token = ServerFrame::Token {
            token: "sy_runner_plain".into(),
            expires_at: None,
        };
        assert_eq!(format!("{token:?}"), r#"ServerFrame { kind: "token", .. }"#);
        let lease = Uuid::nil();
        let input = ServerFrame::Input {
            lease,
            seq: 1,
            text: "typed-text".into(),
        };
        let rendered = format!("{input:?}");
        assert!(rendered.contains(&lease.to_string()) && !rendered.contains("typed-text"));
        let error = ServerFrame::Error {
            code: ErrorCode::UnknownLease,
            lease: Some(lease),
            message: "no such lease".into(),
        };
        let rendered = format!("{error:?}");
        assert!(rendered.contains("UnknownLease") && rendered.contains("no such lease"));
        let welcome = ServerFrame::Welcome {
            runner_id: lease,
            name: "r".into(),
            scope: "space".into(),
            labels: BTreeSet::new(),
            heartbeat_ms: 1,
            lease_ttl_ms: 1,
            max_message_bytes: 1,
            token_expires_at: None,
            token_ttl_ms: 1,
        };
        assert!(format!("{welcome:?}").contains(&format!("runner_id: {lease}")));
    }

    #[test]
    fn unknown_types_and_fields_are_refused() {
        assert!(serde_json::from_str::<RunnerFrame>(r#"{"type":"stdin","lease":"x"}"#).is_err());
        assert!(
            serde_json::from_str::<RunnerFrame>(r#"{"type":"heartbeat","leases":[],"x":1}"#)
                .is_err()
        );
        assert!(serde_json::from_str::<RunnerFrame>(r#"{"type":"token_ack"}"#).is_ok());
    }

    #[test]
    fn json_escaping_stays_within_the_memory_factor() {
        // The worst text: every byte a control character, escaped `\u00XX`.
        let text = "\u{1}".repeat(1024);
        let json = serde_json::to_string(&text).unwrap_or_default();
        assert!(json.len() <= 6 * text.len() + 2, "{}", json.len());
    }
}
