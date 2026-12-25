//! `POST /api/hooks/{slug}/replay` (roadmap Fáze 3, S7): a test run of the hook's script with a
//! delivery as `event()` — against its draft when the script has a pending version, else the
//! approved script with the replaying person's test-run rights. Verification is skipped, the
//! delivery id gets a `replay:` prefix, and the delivery itself is never touched.
//!
//! Rozhodnutí 3/O3: a **stored** delivery is replayed only by whoever may read it (`admin`,
//! `hook.<slug>.review`, the owner of a personal hook) — and the draft-run rules still apply on
//! top (a draft runs only for its author). Everyone else may replay only a pasted payload, so a
//! draft's author never gets a payload they could not otherwise see.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::model::{Scope, TriggerTarget};
use crate::resolve::{EndpointPlan, build_script_plan};
use crate::runtime::TriggerEvent;
use crate::server::state::AppState;
use crate::trigger::delivery::{event_type, hook_event, kept_headers};

use super::access::{self, Kind};
use super::draft_run::draft_package_plan;
use super::hook_deliveries::reviewed;
use super::hooks::readable;
use super::test_run::{ScriptTestResult, script_test};
use super::{ApiError, Caller};

#[derive(Debug, Deserialize)]
pub struct Payload {
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    body: Value,
}

#[derive(Debug, Deserialize)]
pub struct ReplayBody {
    /// A stored delivery (`hook_deliveries.id`) …
    #[serde(default)]
    delivery: Option<Uuid>,
    /// … or a pasted one.
    #[serde(default)]
    payload: Option<Payload>,
    #[serde(default)]
    include_raw: bool,
}

pub async fn replay(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Json(body): Json<ReplayBody>,
) -> Result<Json<ScriptTestResult>, ApiError> {
    let hook = readable(&state, &caller, &slug).await?;
    let target = hook
        .target
        .clone()
        .ok_or_else(|| ApiError::BadRequest("the hook has no script".into()))?;
    let now = Utc::now();
    let (event, event_id) = match (body.delivery, body.payload) {
        (Some(id), _) => {
            let d = reviewed(&state, &caller, &slug, id).await?;
            let replay_id = format!("replay:{}", d.delivery_id);
            let event = hook_event(
                &replay_id,
                d.event_type.as_deref(),
                now,
                &d.headers,
                &d.body,
            );
            (event, d.id)
        }
        (None, Some(p)) => {
            let headers = header_map(&p.headers)?;
            let kept: serde_json::Map<String, Value> = kept_headers(&hook.verify, &headers)
                .into_iter()
                .map(|(k, v)| (k, Value::String(v)))
                .collect();
            let id = Uuid::new_v4();
            let event = hook_event(
                &format!("replay:{id}"),
                event_type(&hook.verify, &headers, &p.body).as_deref(),
                now,
                &Value::Object(kept),
                &p.body,
            );
            (event, id)
        }
        (None, None) => {
            return Err(ApiError::BadRequest(
                "replay takes a stored `delivery` or a pasted `payload`".into(),
            ));
        }
    };
    let plan = plan_for_replay(&state, &caller, &target).await?;
    let trigger = TriggerEvent {
        id: event_id,
        event: Arc::new(event),
    };
    let result = script_test(
        &state,
        &caller,
        plan,
        target.script.as_str(),
        &target.script,
        json!({}),
        body.include_raw,
        Some(trigger),
    )
    .await?;
    Ok(Json(result))
}

/// The draft package when the script is pending (its author only), else the approved package
/// with the caller's test-run rights.
async fn plan_for_replay(
    state: &AppState,
    caller: &Caller,
    target: &TriggerTarget,
) -> Result<Arc<EndpointPlan>, ApiError> {
    if target.scope == Scope::Space
        && let Some(plan) = draft_package_plan(
            state,
            caller,
            &crate::model::EndpointItem::Script(target.script.clone()),
        )
        .await?
    {
        return Ok(Arc::new(plan));
    }
    let scope = access::testable(state, caller, Kind::Script, target.script.as_str()).await?;
    let plan = build_script_plan(&state.stores(), scope, &target.script)
        .await
        .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    Ok(Arc::new(plan))
}

fn header_map(pairs: &BTreeMap<String, String>) -> Result<HeaderMap, ApiError> {
    let mut out = HeaderMap::new();
    for (k, v) in pairs {
        let name = HeaderName::from_bytes(k.to_ascii_lowercase().as_bytes())
            .map_err(|_| ApiError::BadRequest(format!("{k:?} is not a header name")))?;
        let value = HeaderValue::from_str(v)
            .map_err(|_| ApiError::BadRequest(format!("header {k:?} has an invalid value")))?;
        out.insert(name, value);
    }
    Ok(out)
}
