//! `runs` — the audit record of one tool execution. `definition_snapshot` holds the full
//! compiled slice (api_call/script plus its params, projection, the service row minus
//! credentials, and the folded budgets) — with I8 dropped, this is the only answer to
//! "what did this tool look like when it ran", so it must be complete. `definition_digest`
//! is the sha256 of that snapshot's canonical JSON, compared byte-for-byte by the pack
//! export/import round-trip test.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "runs")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// `space` | `user` — see `model::Scope`.
    pub scope_kind: String,
    /// `NULL` for a space object.
    pub owner_id: Option<Uuid>,
    /// Who started the run; `NULL` for the CLI or once the user is deleted.
    pub initiator_user_id: Option<Uuid>,
    /// `NULL` for a trigger's run over a script (Fáze 3).
    pub endpoint_slug: Option<String>,
    pub tool_name: String,
    /// `api_call` | `script` | `endpoint` (a nested endpoint's tool, run as a child run).
    pub target_kind: String,
    pub target_slug: String,
    /// `session` | `oauth` | `idp_token` | `service_token` | `cli` | `hook` | `schedule` (the
    /// trigger's slug in `caller_id`).
    pub caller_kind: String,
    pub caller_id: String,
    /// `session` | `mcp` | `idp_token` | `trigger`, or `NULL` without a delegation.
    pub delegation: Option<String>,
    pub delegation_subject: Option<String>,
    pub request_id: String,
    /// The run's frozen wall-clock start — `script::dates::execution_start()`'s source of truth.
    pub execution_start: DateTimeWithTimeZone,
    #[sea_orm(column_type = "JsonBinary")]
    pub definition_snapshot: Json,
    pub definition_digest: String,
    #[sea_orm(column_type = "JsonBinary")]
    pub input_redacted: Json,
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub output_redacted: Option<Json>,
    /// The lifecycle: `queued` | `running` | `succeeded` | `failed` | `timed_out` | `cancelled` |
    /// `interrupted` | `expired`.
    pub status: String,
    /// Once finished: `ok` | `partial` | `error` | `denied` | `budget_exceeded` | `timeout`.
    pub outcome: Option<String>,
    pub parent_run_id: Option<Uuid>,
    /// `mcp` | `http` | `test` | `cli` | `nested` | `script` | `hook` | `schedule`.
    pub channel: String,
    pub initiator_token_id: Option<Uuid>,
    /// The ancestors' space endpoint slugs (a JSON array of strings).
    #[sea_orm(column_type = "JsonBinary")]
    pub review_lineage: Json,
    pub deadline_at: DateTimeWithTimeZone,
    pub cancel_requested_at: Option<DateTimeWithTimeZone>,
    /// The hook delivery or schedule firing the run serves.
    pub trigger_event_id: Option<Uuid>,
    /// The first `write` dispatch anywhere in the run's tree.
    pub first_write_at: Option<DateTimeWithTimeZone>,
    pub finished_at: Option<DateTimeWithTimeZone>,
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub errors: Option<Json>,
    pub calls_made: i32,
    pub bytes_in: i64,
    pub pages_fetched: i32,
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub budget_snapshot: Option<Json>,
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub timings: Option<Json>,
    /// The run executed a draft (a pending version), not the approved state.
    pub draft: bool,
    /// `"<kind>:<slug>"` -> the version id each space object of the plan ran on.
    #[sea_orm(column_type = "JsonBinary")]
    pub versions: Json,
    /// The draft state layer (a pending version id) a draft run wrote to.
    pub state_layer: Option<Uuid>,
    /// What a command's process did (Fáze 4): argv, exit code, signal, kill reason, byte counts.
    /// Never a secret — credentials reach the process only through its environment.
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub exec: Option<Json>,
    /// What a command's or agent's run was given (issue #51, m0019, `runtime::run_inputs`):
    /// already masked; written by `store::run_inputs`.
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub inputs: Option<Json>,
    pub created_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(has_many = "super::run_calls::Entity")]
    Calls,
}

impl Related<super::run_calls::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Calls.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
