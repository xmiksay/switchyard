//! `POST /api/commands/{slug}/preview` and `POST /api/commands/{slug}/test` (Fáze 4, Fáze 6) —
//! split from `commands.rs`.
//!
//! The preview runs nothing and is every reader's: the shell's argv (the script) and the
//! environment the arguments render to, a scope variable shown as `***`. A test run hands the job to
//! a runner: an approved space command takes `approver`/`admin`; a pending one runs only for its
//! draft's author, and only when that author is an `approver`/`admin` (Rozhodnutí 4/O2, 6/O6) —
//! an `editor` has the preview. A personal command is its owner's to test.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::authz;
use crate::model::{CommandDef, EndpointItem, ObjectKind, Scope};
use crate::server::state::AppState;
use crate::store::{RunOutcome, RunState};
use crate::versioning::content::{Content, command_to_model};

use super::access::{self, Kind};
use super::convert::parse_slug;
use super::draft_run::draft_package_plan;
use super::drafts::{self, shown_content};
use super::test_run::{Waited, run_test_bounded};
use super::{ApiError, Caller};

#[derive(Debug, Default, Deserialize)]
pub(super) struct ArgsBody {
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

/// The definition a reader is shown: a space command's draft if any, a personal one as stored.
async fn shown_def(state: &AppState, scope: Scope, slug: &str) -> Result<CommandDef, ApiError> {
    let parsed = parse_slug(slug).map_err(ApiError::BadRequest)?;
    if !scope.is_space() {
        return state
            .stores()
            .command()
            .get(scope, &parsed)
            .await
            .map_err(ApiError::from_store)?
            .ok_or_else(|| ApiError::NotFound(format!("command {slug:?} not found")));
    }
    let o = drafts::object(state, ObjectKind::Command, &parsed).await?;
    let Some(Content::Command(def)) = shown_content(&o)? else {
        return Err(ApiError::NotFound(format!("command {slug:?} not found")));
    };
    command_to_model(&parsed, &def).map_err(|e| ApiError::BadRequest(e.to_string()))
}

/// The environment a run gets, as a preview shows it (every scope variable as `***`).
pub(crate) fn preview_env(
    def: &CommandDef,
    params_env: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut env: BTreeMap<String, String> = def.env.clone();
    for var in &def.vars {
        env.insert(var.clone(), crate::command::MASK.to_owned());
    }
    env.extend(params_env.clone());
    env.insert("SY_COMMAND".into(), def.slug.as_str().to_owned());
    env.insert("SY_RUN_ID".into(), "<run id>".into());
    env
}

/// What the arguments render to under the definition as shown — or why they do not. Runs
/// nothing; every reader's.
pub(crate) async fn preview_as(
    state: &AppState,
    caller: &Caller,
    slug: &str,
    args: Value,
) -> Result<Value, ApiError> {
    let scope = access::readable(state, caller, Kind::Command, slug).await?;
    let def = shown_def(state, scope, slug).await?;
    Ok(match crate::command::render(&def, &args) {
        Ok(r) => json!({
            "ok": true,
            "argv": r.argv,
            "script": def.script,
            "env": preview_env(&def, &r.params_env),
            "runner": {"labels": def.runner.labels},
        }),
        Err(e) => json!({"ok": false, "error": e.to_string(), "param": e.param()}),
    })
}

pub(super) async fn preview(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Json(body): Json<ArgsBody>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(preview_as(&state, &caller, &slug, body.args()).await?))
}

#[derive(Debug, Serialize)]
pub(crate) struct CommandTestResult {
    run_id: Uuid,
    status: RunState,
    outcome: Option<RunOutcome>,
    /// `exit_code`, `signal`, `stdout`, `stderr` (masked, cut), `duration_ms`, `truncated`.
    value: Option<Value>,
    /// What the job did (`runs.exec`): the runner, kill reason, byte counts, queue time.
    exec: Option<Value>,
    error: Option<String>,
    /// The run executed the command's pending version.
    draft: bool,
}

/// A test run's result, or the id of a run still going after `max_wait`.
pub(crate) enum Tested<T> {
    Done(T),
    Pending(Uuid),
}

/// Test-runs command `slug` with `args` under the rules above, waiting at most `max_wait`
/// (`None`: to its end — the admin API).
pub(crate) async fn test_as(
    state: &AppState,
    caller: &Caller,
    slug: &str,
    args: Value,
    max_wait: Option<Duration>,
) -> Result<Tested<CommandTestResult>, ApiError> {
    let scope = access::readable(state, caller, Kind::Command, slug).await?;
    let parsed = parse_slug(slug).map_err(ApiError::BadRequest)?;
    let item = EndpointItem::Command(parsed.clone());
    let draft = if scope.is_space() {
        draft_package_plan(state, caller, &item).await?
    } else {
        // A personal command is its owner's alone; an admin reads it but never runs it.
        access::writable(state, caller, Kind::Command, slug).await?;
        None
    };
    let is_draft = draft.is_some();
    let plan = match draft {
        Some(plan) => {
            // R4/O2/O6: before approval only an approver/admin author hands it to a space runner.
            if !authz::may_run_unapproved_command(&caller.principal) {
                return Err(ApiError::Forbidden(
                    "an unapproved command runs only for an approver or admin author; use the \
                     preview"
                        .into(),
                ));
            }
            plan
        }
        None => {
            if scope.is_space() && !authz::may_test_command(&caller.principal) {
                return Err(ApiError::Forbidden(
                    "test-running a command takes approver or admin".into(),
                ));
            }
            crate::resolve::build_package_plan(&state.stores(), scope, &item)
                .await
                .map_err(|e| match e {
                    crate::resolve::ResolveError::CommandNotFound { .. } => {
                        ApiError::NotFound(format!("command {slug:?} is not approved yet"))
                    }
                    other => ApiError::BadRequest(other.to_string()),
                })?
        }
    };
    let waited = run_test_bounded(
        state,
        caller,
        Arc::new(plan),
        parsed.as_str(),
        args,
        None,
        max_wait,
    )
    .await?;
    let result = match waited {
        Waited::Done(r) => r,
        Waited::Pending(id) => return Ok(Tested::Pending(id)),
    };
    Ok(Tested::Done(CommandTestResult {
        run_id: result.run_id,
        status: result.status,
        outcome: result.outcome,
        value: result.value,
        exec: result.exec,
        error: result.error,
        draft: is_draft,
    }))
}

pub(super) async fn test(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Json(body): Json<ArgsBody>,
) -> Result<Json<CommandTestResult>, ApiError> {
    match test_as(&state, &caller, &slug, body.args(), None).await? {
        Tested::Done(r) => Ok(Json(r)),
        // An unbounded wait ends with the run; never here.
        Tested::Pending(run_id) => {
            tracing::error!(%run_id, "an unbounded test run came back pending");
            Err(ApiError::Internal)
        }
    }
}
