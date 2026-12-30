//! Plain data shapes for `store::run` — split out purely to keep that file under the workspace's
//! 400-line cap (same reasoning as `runtime::dispatch`'s own `error.rs` split), not because these
//! types belong to a different concern: `RunStore` in `run.rs` is still their only reader/writer.
//! The string codecs live in `run_codec.rs`.

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::model::{Scope, Slug};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunTargetKind {
    ApiCall,
    Script,
    /// A nested endpoint's tool: the run hands the call to a child run on that endpoint.
    Endpoint,
    /// A command (Fáze 4): a process on a runner.
    Command,
    /// An agent (Fáze 7): a oneshot agent CLI on a runner.
    Agent,
}

/// Mirrors `server::identity::CallerKind` one-for-one (`impl From<CallerKind> for
/// RunCallerKind` lives there, since `server` already depends on `store` and not the other way
/// around) — every way switchyard can resolve a caller gets its own value here, so `runs.caller_kind`
/// says what actually authenticated the call instead of collapsing distinct credentials onto
/// whichever variant happened to be hardcoded at a given call site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunCallerKind {
    /// A server-rendered browser session (a cookie, or an admin test run triggered from one).
    Session,
    /// An OAuth 2.1 access token.
    Oauth,
    /// A raw login-IdP access token (2b).
    IdpToken,
    /// A minted, hashed-at-rest bearer token (a user's or a space system token).
    ServiceToken,
    /// The trusted local operator invoking the `switchyard` binary directly.
    Cli,
    /// A hook delivery (Fáze 3); `caller_id` is the hook's slug.
    Hook,
    /// A schedule firing (Fáze 3); `caller_id` is the schedule's slug.
    Schedule,
    /// An agent's run token (Fáze 7); `caller_id` is the agent run's id.
    RunToken,
}

/// How a finished run came out — the fine taxonomy under [`RunState`] (design §4 keeps the
/// lifecycle coarse; filtering and `error_object` need `partial` and `denied`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunOutcome {
    Ok,
    Partial,
    Error,
    Denied,
    BudgetExceeded,
    Timeout,
}

/// A run's lifecycle (design §4). `Queued` and `Expired` exist for the queue that arrives with
/// commands and runners; 2d runs start `Running`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Queued,
    /// A runner holds its lease; the process is not running yet (Fáze 6).
    Dispatched,
    Running,
    Succeeded,
    Failed,
    TimedOut,
    Cancelled,
    Interrupted,
    Expired,
}

impl RunState {
    pub fn is_terminal(self) -> bool {
        !matches!(
            self,
            RunState::Queued | RunState::Dispatched | RunState::Running
        )
    }

    /// The terminal state a finished run's outcome maps to.
    pub fn of_outcome(outcome: RunOutcome) -> Self {
        match outcome {
            RunOutcome::Ok | RunOutcome::Partial => RunState::Succeeded,
            RunOutcome::Error | RunOutcome::Denied | RunOutcome::BudgetExceeded => RunState::Failed,
            RunOutcome::Timeout => RunState::TimedOut,
        }
    }
}

/// Where a run came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunChannel {
    Mcp,
    Http,
    Test,
    Cli,
    /// A nested endpoint's tool, called through its parent endpoint.
    Nested,
    /// `endpoint()` from a script.
    Script,
    /// A hook delivery (Fáze 3).
    Hook,
    /// A schedule firing (Fáze 3).
    Schedule,
}

/// A run as it starts: everything known before it executes.
#[derive(Debug, Clone)]
pub struct NewRun {
    /// The scope of the endpoint the run went through (`resolve::EndpointPlan::scope`).
    pub scope: Scope,
    /// The user who started the run; `None` for the CLI or a space token.
    pub initiator_user_id: Option<Uuid>,
    /// The space token that started it.
    pub initiator_token_id: Option<Uuid>,
    /// `None` for a trigger's run over a script (Fáze 3).
    pub endpoint_slug: Option<Slug>,
    pub tool_name: String,
    pub target_kind: RunTargetKind,
    pub target_slug: Slug,
    pub caller_kind: RunCallerKind,
    pub caller_id: String,
    /// `session` | `mcp` | `idp_token` — where the caller's delegation came from, if any.
    pub delegation: Option<String>,
    /// The delegation's IdP subject (never the token, identity §4).
    pub delegation_subject: Option<String>,
    pub request_id: String,
    /// The run's frozen wall-clock start (`runtime::budget::BudgetMeter::execution_start`) — see
    /// that field's own doc for why it's the source of truth a reproducible script reads from.
    pub execution_start: DateTime<Utc>,
    pub definition_snapshot: Value,
    pub definition_digest: String,
    pub input_redacted: Value,
    /// The run executed a draft (roadmap 2c).
    pub draft: bool,
    /// `"<kind>:<slug>"` -> version id of every space object the run ran on.
    pub versions: Value,
    /// The draft state layer it read through and wrote to.
    pub state_layer: Option<Uuid>,
    pub parent_run_id: Option<Uuid>,
    pub channel: RunChannel,
    /// The space endpoints of every ancestor run (R2d/O3).
    pub review_lineage: Vec<Slug>,
    /// The watchdog: past it the run is `timed_out`.
    pub deadline_at: DateTime<Utc>,
    /// The hook delivery or schedule firing it serves (Fáze 3).
    pub trigger_event_id: Option<Uuid>,
    /// A command's or agent's run starts `queued` until its job gets a slot (Fáze 4, 7).
    pub queued: bool,
    /// The agent of an agent run (Fáze 7); a child run inherits its parent's.
    pub agent_slug: Option<String>,
}

/// How a run ended: everything written when it reaches a terminal state.
#[derive(Debug, Clone)]
pub struct RunFinish {
    pub status: RunState,
    pub outcome: Option<RunOutcome>,
    pub output_redacted: Option<Value>,
    pub errors: Option<Value>,
    pub calls_made: u32,
    pub bytes_in: u64,
    pub pages_fetched: u32,
    pub budget_snapshot: Option<Value>,
    pub timings: Option<Value>,
    /// What a command's process did (`runs.exec`, Fáze 4) — never a secret.
    pub exec: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct NewRunCall {
    pub seq: i32,
    pub instance_slug: Option<Slug>,
    /// `none`, `token`, `app/client_credentials`, `delegated/obo`, …
    pub auth: Option<String>,
    pub api_call_slug: Slug,
    pub service_slug: Slug,
    pub method: http::Method,
    pub url_redacted: String,
    pub headers_redacted: Option<Value>,
    pub body_redacted: Option<Value>,
    pub status_code: Option<u16>,
    pub response_bytes: Option<u64>,
    pub response_truncated: bool,
    pub error: Option<String>,
    pub timings: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct RunSummary {
    pub id: Uuid,
    pub scope: Scope,
    pub initiator_user_id: Option<Uuid>,
    pub initiator_token_id: Option<Uuid>,
    pub endpoint_slug: Option<Slug>,
    pub tool_name: String,
    pub target_kind: RunTargetKind,
    pub target_slug: Slug,
    pub status: RunState,
    pub outcome: Option<RunOutcome>,
    pub parent_run_id: Option<Uuid>,
    pub channel: RunChannel,
    pub calls_made: u32,
    pub bytes_in: u64,
    pub pages_fetched: u32,
    pub created_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

/// Everything [`RunSummary`] has, plus the fields only `GET /api/runs/{id}` — never the list
/// route — has any use for. `definition_snapshot` in particular can be large (the full compiled
/// api_call/script/service/budgets slice, per `runtime::snapshot`'s own doc): keeping it off
/// [`RunSummary`] and therefore off the list route is deliberate, not an oversight to "fix" by
/// merging the two back together.
#[derive(Debug, Clone)]
pub struct RunDetail {
    pub summary: RunSummary,
    pub caller_kind: RunCallerKind,
    pub caller_id: String,
    pub delegation: Option<String>,
    pub delegation_subject: Option<String>,
    pub request_id: String,
    pub execution_start: DateTime<Utc>,
    pub definition_snapshot: Value,
    pub definition_digest: String,
    pub input_redacted: Value,
    pub output_redacted: Option<Value>,
    pub errors: Option<Value>,
    pub budget_snapshot: Option<Value>,
    pub timings: Option<Value>,
    pub draft: bool,
    pub versions: Value,
    pub state_layer: Option<Uuid>,
    pub deadline_at: DateTime<Utc>,
    pub cancel_requested_at: Option<DateTime<Utc>>,
    pub trigger_event_id: Option<Uuid>,
    pub first_write_at: Option<DateTime<Utc>>,
    /// What a command's process did (Fáze 4); `None` for every other run.
    pub exec: Option<Value>,
    /// What a command's or agent's run was given (issue #51, `runtime::run_inputs`).
    pub inputs: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct RunCall {
    pub seq: i32,
    pub instance_slug: Option<Slug>,
    pub auth: Option<String>,
    pub api_call_slug: Slug,
    pub service_slug: Slug,
    pub method: http::Method,
    /// Already redacted at write time (`http::redact::redact_url`, via
    /// `runtime::recorder::row_from_pages`) — safe to expose verbatim (I4).
    pub url_redacted: String,
    /// Already redacted at write time (`http::redact::redact_headers`) — safe to expose verbatim.
    pub headers_redacted: Option<Value>,
    pub status_code: Option<u16>,
    pub response_bytes: Option<u64>,
    pub response_truncated: bool,
    pub error: Option<String>,
    /// The upstream's own response body for this call's last page, as persisted by
    /// `runtime::recorder::new_run_call` — the raw counterpart to the run's own
    /// `output_redacted` (which is the *projected* value). Exposed here because
    /// `server::api`'s test-run routes are the reason "raw vs. projected, side by side" needs
    /// to be recoverable after the fact, not just during the one dispatch that produced it.
    pub response_body: Option<Value>,
}

/// Narrows a [`RunSummary`] listing (issue #64): an empty list on an axis means "no opinion",
/// several values are alternatives (OR), the axes combine with AND; `limit`/`offset` always apply.
#[derive(Debug, Clone, Default)]
pub struct RunFilter {
    /// Only runs in this scope.
    pub scope: Option<Scope>,
    pub endpoint_slugs: Vec<Slug>,
    pub statuses: Vec<RunState>,
    pub outcomes: Vec<RunOutcome>,
    /// Oldest first; the default is newest first. Ties go by id either way.
    pub oldest_first: bool,
    pub limit: u64,
    pub offset: u64,
}

/// Who a run is recorded against: the audit pair (`caller_kind`, `caller_id`) plus the user who
/// initiated it (`None` for the CLI and a space token), which run visibility keys on, and the
/// space token that did.
#[derive(Debug, Clone)]
pub struct RunCaller {
    pub kind: RunCallerKind,
    pub id: String,
    pub user_id: Option<Uuid>,
    pub token_id: Option<Uuid>,
}

/// Which runs a caller may see — `authz::can_read_run` as a query filter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunVisibility {
    /// `admin` and the CLI.
    All,
    /// Runs this user initiated or owns, plus space runs through an endpoint in `review_slugs` —
    /// or under an ancestor run through one (R2d/O3). `endpoints` is the credential's endpoint
    /// restriction (identity §2, RFC 8707): `Some` keeps only runs through one of them or under
    /// an ancestor run through one.
    For {
        user_id: Uuid,
        review_slugs: Vec<String>,
        endpoints: Option<Vec<String>>,
        /// Space triggers whose runs this user reviews (`hook.<slug>.review`,
        /// `schedule.<slug>.review`, Fáze 3), as `(caller_kind, slug)`.
        trigger_reviews: Vec<(String, String)>,
        /// Agents whose runs (and everything under them) this user reads (`agent.<slug>.read`,
        /// Fáze 7). An agent run is never visible to its initiator for that alone.
        agent_reads: Vec<String>,
        /// Agents into whose sessions this user writes (`agent.<slug>.write`, Fáze 8): the
        /// sessions' own runs (`runs.session_id`), nothing else of the agent's tree.
        agent_writes: Vec<String>,
    },
    /// A space token: only the runs it started.
    Token(Uuid),
}
