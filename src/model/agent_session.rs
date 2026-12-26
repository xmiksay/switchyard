//! An interactive agent session and its messages (roadmap Fáze 8, Rozhodnutí 8) — plain data, as
//! `store::AgentSessionStore` returns it.

use chrono::{DateTime, Utc};
use serde::Serialize;
use uuid::Uuid;

use super::Scope;

/// Where a session is. A run waiting for input is still `running`: this is the session's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionPhase {
    /// Its run is queued or setting up, no turn yet.
    Starting,
    /// The agent works on a message.
    Working,
    /// A turn ended; the session waits for the next message (until its idle timeout).
    WaitingInput,
    /// Its run ended; a message continues it while `resumable_until` lasts.
    Ended,
}

impl SessionPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            SessionPhase::Starting => "starting",
            SessionPhase::Working => "working",
            SessionPhase::WaitingInput => "waiting_input",
            SessionPhase::Ended => "ended",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "starting" => SessionPhase::Starting,
            "working" => SessionPhase::Working,
            "waiting_input" => SessionPhase::WaitingInput,
            "ended" => SessionPhase::Ended,
            _ => return None,
        })
    }
}

/// The most a message holds (bytes; `CHECK` and `413`).
pub const MAX_MESSAGE_BYTES: usize = 32 * 1024;
/// The most messages a session holds that its process has not got yet (`429 session_busy`).
pub const MAX_QUEUED_MESSAGES: i64 = 10;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AgentSession {
    /// Its first run's id.
    pub id: Uuid,
    #[serde(skip)]
    pub scope: Scope,
    pub agent_slug: String,
    pub definition_digest: String,
    pub draft: bool,
    pub started_by: Option<Uuid>,
    /// The script whose `agent()` started it (only it may `agent_send`).
    pub started_by_script: Option<String>,
    #[serde(skip)]
    pub cli_session_id: Option<String>,
    #[serde(skip)]
    pub runner_id: Option<Uuid>,
    pub current_run_id: Option<Uuid>,
    pub phase: SessionPhase,
    pub ended_by: Option<String>,
    pub turns: i32,
    pub cost_usd: f64,
    pub idle_timeout_ms: i64,
    pub workspace_ttl_ms: i64,
    pub idle_deadline_at: Option<DateTime<Utc>>,
    pub resumable_until: Option<DateTime<Utc>>,
    pub last_text: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Who wrote a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MessageAuthor {
    /// `user` or `script`.
    pub kind: &'static str,
    pub user_id: Option<Uuid>,
    /// A script's run (`agent_send`).
    pub run_id: Option<Uuid>,
    pub script: Option<String>,
}

impl MessageAuthor {
    pub fn user(user_id: Option<Uuid>) -> Self {
        Self {
            kind: "user",
            user_id,
            run_id: None,
            script: None,
        }
    }

    pub fn script(user_id: Option<Uuid>, run_id: Uuid, script: &str) -> Self {
        Self {
            kind: "script",
            user_id,
            run_id: Some(run_id),
            script: Some(script.to_owned()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AgentMessage {
    pub id: Uuid,
    pub session_id: Uuid,
    /// The run it was delivered to.
    pub run_id: Option<Uuid>,
    pub seq: i32,
    pub author: MessageAuthor,
    pub text: String,
    pub delivered_at: Option<DateTime<Utc>>,
    /// The session's turn this message opened.
    pub answered_turn: Option<i32>,
    /// What that turn cost.
    pub cost_usd: Option<f64>,
    pub created_at: DateTime<Utc>,
}

/// A session's first row, written with its first run.
#[derive(Debug, Clone)]
pub struct NewSession {
    pub id: Uuid,
    pub scope: Scope,
    pub agent_slug: String,
    pub definition_digest: String,
    pub draft: bool,
    pub started_by: Option<Uuid>,
    pub started_by_script: Option<String>,
    pub idle_timeout_ms: u64,
    pub workspace_ttl_ms: u64,
    /// The opening prompt (cut to [`MAX_MESSAGE_BYTES`]) and its author.
    pub prompt: String,
    pub author: MessageAuthor,
}

/// What posting a message did.
#[derive(Debug, Clone, PartialEq)]
pub enum Posted {
    /// The live run gets it after its current turn.
    Queued { message: Uuid, seq: i32 },
    /// The session had ended: it was claimed for a continuation (phase `starting`, keeping its
    /// run, `ended_by` and window until the new run attaches), which the caller starts — or
    /// undoes with `AgentSessionStore::undo_continue`. A claim nothing attaches or undoes is
    /// ended again by the settle sweep after two minutes.
    Continue {
        message: Uuid,
        seq: i32,
        /// The run it ended on, as the locked row had it: the undo applies only while it is
        /// still the session's run.
        previous_run: Option<Uuid>,
    },
    /// Too many undelivered messages, or its run just ended and the session is not settled yet.
    Busy,
    /// Ended and past `resumable_until`, a draft's, or without a workspace to resume.
    NotResumable,
}
