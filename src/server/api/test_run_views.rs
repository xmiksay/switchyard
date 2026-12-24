//! The per-call view of a script test run — split from `test_run` to keep it under the line cap.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::model::Slug;
use crate::resolve::EndpointPlan;
use crate::runtime::dispatch::{self, CallName};
use crate::runtime::partial::BatchEntry;
use crate::store::{RunCall, RunVisibility, Stores};

use super::ApiError;

/// One `api()`/`api_many()`/`api_try()` item the script made. A call refused before any HTTP
/// request (argument validation, the run's call budget) has no `run_calls` row, so it is listed
/// from the run's in-memory entries instead — `status_code`/`response_bytes`/`raw` all `None`,
/// `error` set.
#[derive(Debug, Serialize)]
pub struct ScriptCallView {
    pub seq: i32,
    pub api_call_slug: String,
    pub service_slug: String,
    pub status_code: Option<u16>,
    pub response_bytes: Option<u64>,
    /// The raw upstream body — only when the test asked for it (`include_raw`, issue #9).
    pub raw: Option<Value>,
    /// The same tagged `{kind, message, status, ...}` object the script itself saw
    /// (`runtime::error_object`); `None` for a successful call.
    pub error: Option<Value>,
}

/// Walks the run's entries (the script's own call order) and enriches each with its persisted
/// `run_calls` row when there is one — the row is what holds the redacted response body.
pub(super) async fn script_call_views(
    stores: &Stores,
    plan: &EndpointPlan,
    script_slug: &Slug,
    run_id: Uuid,
    entries: &[BatchEntry],
    include_raw: bool,
) -> Result<Vec<ScriptCallView>, ApiError> {
    let found = stores
        .run()
        .get(&RunVisibility::All, run_id)
        .await
        .map_err(ApiError::from_store)?;
    let mut rows: BTreeMap<i32, RunCall> = found
        .map(|(_, calls)| calls)
        .unwrap_or_default()
        .into_iter()
        .map(|c| (c.seq, c))
        .collect();
    Ok(entries
        .iter()
        .map(|entry| {
            let seq = entry.index as i32;
            let error = entry.outcome.error_object();
            match rows.remove(&seq) {
                Some(c) => ScriptCallView {
                    seq,
                    api_call_slug: c.api_call_slug.as_str().to_owned(),
                    service_slug: c.service_slug.as_str().to_owned(),
                    status_code: c.status_code,
                    response_bytes: c.response_bytes,
                    raw: c.response_body.filter(|_| include_raw),
                    error,
                },
                None => {
                    // An entry only exists once the bridge already resolved its alias, so this
                    // lookup cannot miss; the alias itself is the fallback if it ever did.
                    let planned = entry.name.split_once('.').and_then(|(i, m)| {
                        let name = CallName::Method {
                            instance: i.to_owned(),
                            method: m.to_owned(),
                        };
                        dispatch::resolve(plan, Some(script_slug), &name).ok()
                    });
                    ScriptCallView {
                        seq,
                        api_call_slug: planned.map_or_else(
                            || entry.name.clone(),
                            |(_, p)| p.api_call.slug.as_str().to_owned(),
                        ),
                        service_slug: planned
                            .map(|(_, p)| p.service.slug.as_str().to_owned())
                            .unwrap_or_default(),
                        status_code: None,
                        response_bytes: None,
                        raw: None,
                        error,
                    }
                }
            }
        })
        .collect())
}
