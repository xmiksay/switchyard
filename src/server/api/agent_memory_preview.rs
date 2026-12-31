//! An agent's memory in `agent.preview` (issue #65): what a run would get of it.

use serde_json::{Value, json};

use crate::agent::memory::render;
use crate::authz;
use crate::server::state::AppState;

use super::Caller;
use super::agent_memory::overview_files;

/// What a run would get of the memory (`agent.preview`): `null` when it is off; the files'
/// slugs and briefs (the index) only to who may read the memory — the preview is every reader's.
pub(crate) async fn preview(
    state: &AppState,
    caller: &Caller,
    scope: crate::model::Scope,
    slug: &crate::model::Slug,
    spec: &crate::agent::AgentSpec,
) -> Value {
    let limits = spec.memory_limits();
    if !limits.enabled() {
        return Value::Null;
    }
    let mut out = json!({"limits": limits, "instruction": render::instruction(&limits)});
    if authz::can_read_agent_memory(&caller.principal, &scope, slug).is_ok() {
        let view = crate::model::MemoryView::live(scope, slug.clone());
        match overview_files(state, &view).await {
            Ok((index, _)) => out["index"] = json!(index),
            Err(e) => tracing::error!(error = %e, "reading an agent's memory for a preview failed"),
        }
    }
    out
}
