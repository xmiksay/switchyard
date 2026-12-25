//! `GET/POST/PUT/DELETE /api/commands[/{slug}]`, `POST /api/commands/{slug}/argv` and
//! `POST /api/commands/{slug}/test` (roadmap Fáze 4).
//!
//! Commands live in the space only: a personal one needs a runner (Fáze 6) and is refused `422`
//! (`personal_commands_need_runner`). Every member reads them (drafts too); `editor`/`admin`
//! propose drafts; an approval makes one runnable. The argv preview runs nothing and is every
//! reader's. A test run executes a real process on the server: an approved command takes
//! `approver`/`admin`; a pending one runs only for its draft's author, and only when that author
//! is an `approver`/`admin` (Rozhodnutí 4/O2) — an `editor` has the preview.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::authz;
use crate::model::{EndpointItem, ObjectKind, Scope, ScopeKind};
use crate::pack::PackCommand;
use crate::server::state::AppState;
use crate::store::{PERSONAL_COMMANDS_NEED_RUNNER, RunOutcome, RunState};
use crate::versioning::content::{Content, command_to_model};

use super::access::{self, Kind};
use super::convert::parse_slug;
use super::draft_run::draft_package_plan;
use super::drafts::{self, shown_content};
use super::dto::{CommandCreate, CommandView};
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/commands", get(list).post(create))
        .route("/commands/{slug}", get(get_one).put(update).delete(remove))
        .route("/commands/{slug}/argv", post(argv))
        .route("/commands/{slug}/test", post(test))
}

fn personal_refused() -> ApiError {
    ApiError::Unprocessable(vec![format!(
        "{PERSONAL_COMMANDS_NEED_RUNNER}: commands run on the server and exist only in the \
         space; a personal command needs a runner (roadmap Fáze 6)"
    )])
}

async fn list(
    State(state): State<AppState>,
    caller: Caller,
) -> Result<Json<Vec<CommandView>>, ApiError> {
    if !authz::can_read(&caller.principal, &Scope::Space) {
        return Ok(Json(Vec::new()));
    }
    Ok(Json(super::space::list_commands(&state).await?))
}

async fn get_one(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<Json<CommandView>, ApiError> {
    access::readable(&state, &caller, Kind::Command, &slug).await?;
    Ok(Json(super::space::get_command(&state, &slug).await?))
}

async fn create(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<CommandCreate>,
) -> Result<(StatusCode, Json<CommandView>), ApiError> {
    if body.scope != ScopeKind::Space {
        return Err(personal_refused());
    }
    access::create_scope(&caller, Kind::Command, ScopeKind::Space)?;
    let view = super::space::put_command(&state, &caller, &body.slug, body.def, true).await?;
    Ok((StatusCode::CREATED, Json(view)))
}

async fn update(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Json(body): Json<PackCommand>,
) -> Result<Json<CommandView>, ApiError> {
    access::writable(&state, &caller, Kind::Command, &slug).await?;
    Ok(Json(
        super::space::put_command(&state, &caller, &slug, body, false).await?,
    ))
}

async fn remove(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<StatusCode, ApiError> {
    access::writable(&state, &caller, Kind::Command, &slug).await?;
    super::space::delete(&state, &caller, ObjectKind::Command, &slug).await
}

#[derive(Debug, Default, Deserialize)]
struct ArgsBody {
    /// Missing or `null`: `{}`.
    #[serde(default)]
    args: Option<Value>,
}

impl ArgsBody {
    fn args(&self) -> Value {
        match &self.args {
            None | Some(Value::Null) => json!({}),
            Some(v) => v.clone(),
        }
    }
}

/// The exact argv the arguments render to under the definition as shown (its draft, if any) —
/// or why they do not. Nothing runs.
async fn argv(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Json(body): Json<ArgsBody>,
) -> Result<Json<Value>, ApiError> {
    access::readable(&state, &caller, Kind::Command, &slug).await?;
    let parsed = parse_slug(&slug).map_err(ApiError::BadRequest)?;
    let o = drafts::object(&state, ObjectKind::Command, &parsed).await?;
    let Some(Content::Command(def)) = shown_content(&o)? else {
        return Err(ApiError::NotFound(format!("command {slug:?} not found")));
    };
    let def = command_to_model(&parsed, &def).map_err(|e| ApiError::BadRequest(e.to_string()))?;
    Ok(Json(match crate::command::render(&def, &body.args()) {
        Ok(argv) => json!({"ok": true, "argv": argv}),
        Err(e) => json!({"ok": false, "error": e.to_string(), "param": e.param()}),
    }))
}

#[derive(Debug, Serialize)]
struct CommandTestResult {
    run_id: Uuid,
    status: RunState,
    outcome: Option<RunOutcome>,
    /// `exit_code`, `signal`, `stdout`, `stderr` (masked, cut), `duration_ms`, `truncated`.
    value: Option<Value>,
    /// What the process did (`runs.exec`): argv, kill reason, byte counts, queue time.
    exec: Option<Value>,
    error: Option<String>,
    /// The run executed the command's pending version.
    draft: bool,
}

async fn test(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Json(body): Json<ArgsBody>,
) -> Result<Json<CommandTestResult>, ApiError> {
    access::readable(&state, &caller, Kind::Command, &slug).await?;
    let parsed = parse_slug(&slug).map_err(ApiError::BadRequest)?;
    let item = EndpointItem::Command(parsed.clone());
    let draft = draft_package_plan(&state, &caller, &item).await?;
    let is_draft = draft.is_some();
    let plan = match draft {
        Some(plan) => {
            // O2: before approval only an approver/admin author runs a process.
            if !authz::may_run_unapproved_command(&caller.principal) {
                return Err(ApiError::Forbidden(
                    "an unapproved command runs only for an approver or admin author; use the \
                     argv preview"
                        .into(),
                ));
            }
            plan
        }
        None => {
            if !authz::may_test_command(&caller.principal) {
                return Err(ApiError::Forbidden(
                    "test-running a command takes approver or admin".into(),
                ));
            }
            crate::resolve::build_package_plan(&state.stores(), Scope::Space, &item)
                .await
                .map_err(|e| match e {
                    crate::resolve::ResolveError::CommandNotFound { .. } => {
                        ApiError::NotFound(format!("command {slug:?} is not approved yet"))
                    }
                    other => ApiError::BadRequest(other.to_string()),
                })?
        }
    };
    let result = super::test_run::run_test(
        &state,
        &caller,
        Arc::new(plan),
        parsed.as_str(),
        body.args(),
        None,
    )
    .await?;
    Ok(Json(CommandTestResult {
        run_id: result.run_id,
        status: result.status,
        outcome: result.outcome,
        value: result.value,
        exec: result.exec,
        error: result.error,
        draft: is_draft,
    }))
}
