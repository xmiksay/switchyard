//! Protocol v1 between the server and a runner daemon (roadmap Fáze 6, `docs/runners.md`): JSON
//! text frames over one WebSocket (`GET /runner/connect`, the runner's token in the
//! `Authorization` header). Pure (serde, no I/O); both sides share it. An unknown frame type or
//! field is a protocol error.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::exec::Stream;

pub const PROTOCOL: u32 = 1;

/// One stream's result as a runner reports it: already masked and cut
/// (`command::output::finish`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamResult {
    pub text: String,
    pub bytes: u64,
    pub truncated: bool,
}

/// How a lease's process ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum JobResult {
    Exited {
        exit_code: Option<i32>,
        signal: Option<i32>,
        timed_out: bool,
        duration_ms: u64,
        queued_ms: u64,
        stdout: StreamResult,
        stderr: StreamResult,
    },
    SpawnFailed {
        message: String,
    },
}

/// Runner → server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    Finish {
        lease: Uuid,
        result: JobResult,
    },
    /// Asks for a fresh runner token (sliding expiry, Rozhodnutí 6/O3).
    TokenRefresh {},
    /// The token of the last `token` frame is stored; the old one may go.
    TokenAck {},
}

/// Server → runner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    /// A job. The only frame a credential travels in (I4): `env` holds the `env_from` values,
    /// `mask` names the variables the output must never show.
    Lease {
        lease: Uuid,
        run_id: Uuid,
        command: String,
        argv: Vec<String>,
        env: BTreeMap<String, String>,
        mask: BTreeSet<String>,
        max_duration_ms: u64,
        max_output_bytes: u64,
    },
    /// Stop the lease's process (Stop, the server's watchdog, revocation, an unknown lease).
    Cancel { lease: Uuid },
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
            ServerFrame::Token { .. } => "token",
            ServerFrame::Error { .. } => "error",
        }
    }
}

impl RunnerFrame {
    pub fn kind(&self) -> &'static str {
        match self {
            RunnerFrame::Hello { .. } => "hello",
            RunnerFrame::Heartbeat { .. } => "heartbeat",
            RunnerFrame::Started { .. } => "started",
            RunnerFrame::Event { .. } => "event",
            RunnerFrame::Finish { .. } => "finish",
            RunnerFrame::TokenRefresh {} => "token_refresh",
            RunnerFrame::TokenAck {} => "token_ack",
        }
    }

    /// The lease a frame is about, if any.
    pub fn lease(&self) -> Option<Uuid> {
        match self {
            RunnerFrame::Started { lease }
            | RunnerFrame::Event { lease, .. }
            | RunnerFrame::Finish { lease, .. } => Some(*lease),
            _ => None,
        }
    }
}

/// The largest frame either side accepts for a job of `max_output_bytes` per stream: room for
/// lossy UTF-8 and JSON escaping of both streams.
pub fn max_message_bytes(max_output_bytes: u64) -> u64 {
    64 * 1024 + 12 * max_output_bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        let lease = Uuid::new_v4();
        let frames = vec![
            RunnerFrame::Hello {
                protocol: 1,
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
            RunnerFrame::Finish {
                lease,
                result: JobResult::SpawnFailed {
                    message: "no".into(),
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
}
