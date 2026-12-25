//! `POST /api/v1/agents/{agent}?wait=<seconds>` (roadmap Fáze 7): starts an agent (`channel =
//! http`) with `{prompt?, skill?, vars?}` and waits like a tool call — `200` with the result when
//! it ended in time, else `202` + `Location: /api/v1/runs/{id}`. Every refusal comes before a run
//! exists: `404 {"error":"not_found"}` for an agent that does not exist or the caller may not
//! start (`authz::can_start_agent`), `400` for a bad body, `409 agent_busy`, `429
//! daily_budget_exceeded`, `422` for an agent that does not plan. Reading the run afterwards takes
//! `agent.<slug>.read` (or `admin`, or owning a personal agent) — starting it is not enough.

use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::model::Slug;
use crate::runtime::RunSpec;
use crate::server::state::AppState;
use crate::store::RunChannel;

use super::call::CallQuery;

fn refusal(status: StatusCode, error: &str, message: String) -> Response {
    (status, Json(json!({"error": error, "message": message}))).into_response()
}

pub(super) async fn start(
    State(state): State<AppState>,
    Path(agent): Path<String>,
    Query(q): Query<CallQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let caller = match super::bearer(&state, &headers).await {
        Ok(c) => c,
        Err(r) => return r.into_response(),
    };
    let Ok(slug) = agent.parse::<Slug>() else {
        return super::not_found();
    };
    let stores = state.stores();
    let scope = match stores.agent().scope_of(&slug).await {
        Ok(Some(scope)) => scope,
        Ok(None) => return super::not_found(),
        Err(e) => {
            tracing::error!(error = %e, "api v1: looking up an agent failed");
            return super::internal();
        }
    };
    if !crate::authz::can_start_agent(&caller.principal, &scope, &slug) {
        return super::not_found();
    }
    let args = match super::call::parse_args(&body)
        .and_then(|a| crate::runtime::agent::parse_args(&a).map(|_| a))
    {
        Ok(a) => a,
        Err(message) => return refusal(StatusCode::BAD_REQUEST, "invalid_arguments", message),
    };
    let plan = match crate::resolve::agent::agent_package(&stores, scope, &slug).await {
        Ok(p) => Arc::new(p),
        Err(crate::resolve::ResolveError::AgentNotFound { .. }) => return super::not_found(),
        Err(e) => {
            return refusal(
                StatusCode::UNPROCESSABLE_ENTITY,
                "agent_invalid",
                e.to_string(),
            );
        }
    };
    let exec = state.executor();
    if let Some(planned) = plan.agents.get(&slug)
        && let Err((kind, message)) = exec
            .agent_limits(planned, caller.principal.user_id(), None)
            .await
    {
        let status = match kind {
            "agent_busy" => StatusCode::CONFLICT,
            "daily_budget_exceeded" => StatusCode::TOO_MANY_REQUESTS,
            "internal" => return super::internal(),
            _ => StatusCode::UNPROCESSABLE_ENTITY,
        };
        return refusal(status, kind, message);
    }
    let spec = RunSpec {
        plan,
        tool: slug.as_str().to_owned(),
        args,
        who: caller.principal.clone(),
        caller: caller.run_caller(),
        delegation: crate::credential::Delegation::None,
        channel: RunChannel::Http,
        parent: None,
        trigger: None,
    };
    let handle = match state.runs.launch(exec, spec).await {
        Ok(h) => h,
        Err(e) => {
            tracing::error!(error = %e, "api v1: starting an agent failed");
            return super::internal();
        }
    };
    super::call::answer(&state, handle, q.wait).await
}
