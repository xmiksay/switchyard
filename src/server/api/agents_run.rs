//! `POST /api/agents/{slug}/preview` and `POST /api/agents/{slug}/test` (roadmap Fáze 7).
//!
//! The preview runs nothing and is every reader's: the prompt, the workspace files, the setup
//! steps (credentials as `***`), the tools, the endpoints and the runner. A test run hands the
//! job to a runner like a command's: an approved space agent takes `approver`/`admin`; a pending
//! one runs only for its draft's author, and only when that author is an `approver`/`admin`
//! (R6/O6) — an `editor` has the preview. A personal agent is its owner's to test. A session
//! agent's test (Fáze 8) starts a session and answers `{session_id, run_id}` at once; a draft's
//! session never continues.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State};
use serde_json::{Value, json};

use crate::agent::AgentSpec;
use crate::authz;
use crate::model::{ObjectKind, Scope, Slug};
use crate::resolve::EndpointPlan;
use crate::secret::Secret;
use crate::server::state::AppState;
use crate::versioning::content::Content;

use super::access::{self, Kind};
use super::convert::parse_slug;
use super::draft_run::{approved_containers, layer_of, mark_draft, set_entries};
use super::drafts::{self, shown_content};
use super::{ApiError, Caller};

/// The spec a reader is shown: a space agent's draft if any, a personal one as stored.
async fn shown_spec(state: &AppState, scope: Scope, slug: &Slug) -> Result<AgentSpec, ApiError> {
    let missing = || ApiError::NotFound(format!("agent {:?} not found", slug.as_str()));
    if !scope.is_space() {
        return Ok(state
            .stores()
            .agent()
            .get(scope, slug)
            .await
            .map_err(ApiError::from_store)?
            .ok_or_else(missing)?
            .spec);
    }
    let o = drafts::object(state, ObjectKind::Agent, slug).await?;
    match shown_content(&o)? {
        Some(Content::Agent(spec)) => Ok(spec),
        _ => Err(missing()),
    }
}

pub(super) async fn preview(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Json(args): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(preview_as(&state, &caller, &slug, args).await?))
}

/// What a run of agent `slug` would get under the definition as shown — or why the arguments
/// do not render. Runs nothing; every reader's.
pub(crate) async fn preview_as(
    state: &AppState,
    caller: &Caller,
    slug: &str,
    args: Value,
) -> Result<Value, ApiError> {
    let scope = access::readable(state, caller, Kind::Agent, slug).await?;
    let parsed = parse_slug(slug).map_err(ApiError::BadRequest)?;
    let spec = shown_spec(state, scope, &parsed).await?;
    let args = match crate::runtime::agent::parse_args(&args) {
        Ok(a) => a,
        Err(e) => return Ok(json!({"ok": false, "error": e})),
    };
    let params = spec.params().map_err(ApiError::BadRequest)?;
    let params_env = match crate::command::render::render_params(&params, &args.vars) {
        Ok(env) => env,
        Err(e) => {
            return Ok(json!({"ok": false, "error": e.to_string(), "param": e.param()}));
        }
    };
    let mut skills = BTreeMap::new();
    for s in &spec.skills {
        if let Ok(p) = s.parse::<Slug>()
            && let Ok(Some(def)) = state.stores().skill().get(scope, &p).await
        {
            skills.insert(s.clone(), def.spec);
        }
    }
    let masked: BTreeMap<String, Secret> = crate::model::setup::setup_instances(&spec.setup)
        .into_iter()
        .map(|i| (i, Secret::from_raw(crate::command::MASK.to_owned())))
        .collect();
    let masked_vars: BTreeMap<String, Secret> = crate::model::setup::setup_vars(&spec.setup)
        .into_iter()
        .map(|v| (v, Secret::from_raw(crate::command::MASK.to_owned())))
        .collect();
    let setup = crate::setup::render(&spec.setup, &params_env, &masked, &masked_vars)
        .map(|(steps, _)| json!(steps))
        .unwrap_or_else(|e| json!({"error": e.to_string()}));
    let vars: BTreeMap<String, Value> = args
        .vars
        .as_object()
        .map(|o| o.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default();
    Ok(json!({
        "ok": true,
        "prompt": crate::agent::prompt::render(&spec, &vars, args.prompt.as_deref(), args.skill.as_deref()),
        "files": crate::agent::prompt::workspace_files(&spec, &skills),
        "setup": setup,
        "model": spec.model,
        "permission_mode": spec.permission_mode,
        "allowed_tools": spec.allowed_tools,
        "disallowed_tools": crate::agent::prompt::disallowed(&spec),
        "endpoints": spec.endpoints,
        "runner": {"labels": spec.runner.labels},
        "env": preview_env(&spec, slug),
        "memory": super::agent_memory_preview::preview(state, caller, scope, &parsed, &spec).await,
    }))
}

/// The agent process's environment as a preview shows it: every scope variable and the run
/// token as `***`.
fn preview_env(spec: &AgentSpec, slug: &str) -> BTreeMap<String, Value> {
    let mut env: BTreeMap<String, Value> = spec
        .vars
        .iter()
        .map(|v| (v.clone(), json!(crate::command::MASK)))
        .collect();
    env.insert("SY_RUN_TOKEN".into(), json!(crate::command::MASK));
    env.insert("SY_RUN_ID".into(), json!("<run id>"));
    env.insert("SY_AGENT".into(), json!(slug));
    env
}

/// The draft plan of a space agent with a pending version, for its author only.
async fn draft_plan(
    state: &AppState,
    caller: &Caller,
    slug: &Slug,
) -> Result<Option<EndpointPlan>, ApiError> {
    let o = drafts::object(state, ObjectKind::Agent, slug).await?;
    let Some(current) = o.pending.as_ref() else {
        return Ok(None);
    };
    authz::can_run_draft(&caller.principal, current.author).map_err(|_| {
        ApiError::Forbidden(
            "a draft runs only for the author of its current pending version".into(),
        )
    })?;
    let (versions, changes) = set_entries(state, vec![current.id]).await?;
    let mut plan = crate::versioning::draft_agent_package(&state.stores(), &versions, slug)
        .await
        .map_err(ApiError::from_store)?
        .map_err(|e| ApiError::Validation(vec![e]))?
        .map_err(ApiError::BadRequest)?;
    let containing = approved_containers(state).await?;
    mark_draft(&mut plan, caller, &changes, &containing, layer_of(current));
    Ok(Some(plan))
}

pub(super) async fn test(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Json(args): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(test_as(&state, &caller, &slug, args, None).await?))
}

/// Test-runs agent `slug` under the rules above. A oneshot waits at most `max_wait` (`None`: to
/// its end — the admin API) and answers its result, or `{run_id, status, pending: true}` when
/// it is still going; a session agent's test starts the session and answers
/// `{session_id, run_id}` at once (it goes on in the chat).
pub(crate) async fn test_as(
    state: &AppState,
    caller: &Caller,
    slug: &str,
    args: Value,
    max_wait: Option<Duration>,
) -> Result<Value, ApiError> {
    let scope = access::readable(state, caller, Kind::Agent, slug).await?;
    let parsed = parse_slug(slug).map_err(ApiError::BadRequest)?;
    let draft = if scope.is_space() {
        draft_plan(state, caller, &parsed).await?
    } else {
        // A personal agent is its owner's alone; an admin reads it but never runs it.
        access::writable(state, caller, Kind::Agent, slug).await?;
        None
    };
    let is_draft = draft.is_some();
    let plan = match draft {
        Some(plan) => {
            if !authz::may_run_unapproved_command(&caller.principal) {
                return Err(ApiError::Forbidden(
                    "an unapproved agent runs only for an approver or admin author; use the \
                     preview"
                        .into(),
                ));
            }
            plan
        }
        None => {
            if scope.is_space() && !authz::may_test_command(&caller.principal) {
                return Err(ApiError::Forbidden(
                    "test-running an agent takes approver or admin".into(),
                ));
            }
            crate::resolve::agent::agent_package(&state.stores(), scope, &parsed)
                .await
                .map_err(|e| match e {
                    crate::resolve::ResolveError::AgentNotFound { .. } => {
                        ApiError::NotFound(format!("agent {slug:?} is not approved yet"))
                    }
                    other => ApiError::BadRequest(other.to_string()),
                })?
        }
    };
    let args = match args {
        Value::Null => json!({}),
        v => v,
    };
    let session = plan
        .agents
        .get(&parsed)
        .is_some_and(|a| a.def.spec.is_session());
    if session {
        // A session is a conversation, not a call: it answers at once (Fáze 8).
        let spec = super::test_run::spec(caller, Arc::new(plan), parsed.as_str(), args);
        let handle = state
            .runs
            .launch(state.executor(), spec)
            .await
            .map_err(|_| ApiError::Internal)?;
        super::agent_sessions_core::await_session(state, handle.id()).await;
        return Ok(json!({
            "session_id": handle.id(),
            "run_id": handle.id(),
            "draft": is_draft,
        }));
    }
    let waited = super::test_run::run_test_bounded(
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
        super::test_run::Waited::Done(r) => r,
        super::test_run::Waited::Pending(run_id) => {
            return Ok(json!({"run_id": run_id, "pending": true, "draft": is_draft}));
        }
    };
    let cost = state
        .stores()
        .run()
        .cost_of(result.run_id)
        .await
        .map_err(ApiError::from_store)?;
    Ok(json!({
        "run_id": result.run_id,
        "status": result.status,
        "outcome": result.outcome,
        "value": result.value,
        "exec": result.exec,
        "error": result.error,
        "cost_usd": cost,
        "draft": is_draft,
    }))
}
