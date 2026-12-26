//! A run's body: what its tool does — a script, an api_call, a nested endpoint's tool or a
//! command — split from `run.rs` to keep it under the line cap. Whatever happens in here ends in a
//! [`Body`]; `run::drive` records it.

use std::sync::Arc;

use serde_json::Value;

use crate::resolve::plan::ToolTarget;
use crate::script::{RunScriptError, ScriptHost, StateAccess, run_script};
use crate::store::{RunOutcome, RunState};

use super::credentials::RunCredentials;
use super::dispatch::{CallName, DispatchContext};
use super::fanout::ConcurrencyLimits;
use super::inflight::InFlightCall;
use super::partial::run_batch;
use super::run::{RunLink, RunSpec, Started};
use super::{Executor, batch_outcome, entry_error_string};

/// What the body of a run produced.
pub(crate) struct Body {
    pub(crate) outcome: RunOutcome,
    pub(crate) value: Option<Value>,
    pub(crate) error: Option<String>,
    pub(crate) failure: Option<crate::script::ScriptFailure>,
    /// A state other than the outcome's: `expired` (a command that never got a slot).
    pub(crate) status: Option<RunState>,
    /// What a command's process did (`runs.exec`).
    pub(crate) exec: Option<Value>,
}

impl Default for Body {
    fn default() -> Self {
        Body {
            outcome: RunOutcome::Error,
            value: None,
            error: None,
            failure: None,
            status: None,
            exec: None,
        }
    }
}

impl Executor {
    pub(super) async fn body(&self, spec: &RunSpec, started: &Started, link: &RunLink<'_>) -> Body {
        let plan = &*spec.plan;
        let Some(tool) = plan.tool(&spec.tool) else {
            return Body::error(RunOutcome::Error, format!("unknown tool {:?}", spec.tool));
        };
        let credentials = RunCredentials::new(
            Arc::clone(&self.minter),
            Some(self.stores.clone()),
            spec.delegation.clone(),
        );
        let ctx = DispatchContext {
            pool: &self.pool,
            policy: &self.policy,
            credentials: &credentials,
            max_redirects: self.max_redirects,
        };
        let limits = ConcurrencyLimits::build(plan, tool.budgets.max_concurrency);
        let meter = &started.meter;
        match &tool.target {
            ToolTarget::Script(script_slug) => {
                let Some(script) = plan.scripts.get(script_slug) else {
                    return Body::error(
                        RunOutcome::Error,
                        format!(
                            "tool {:?} names a script that is not on this endpoint's plan",
                            spec.tool
                        ),
                    );
                };
                let host = ScriptHost {
                    engine: Arc::clone(&self.engine),
                    plan,
                    ctx: &ctx,
                    limits: &limits,
                    meter,
                    state: Some(StateAccess {
                        store: self.stores.state(),
                        scope: plan.scope,
                        layer: plan.draft.as_ref().map(|d| d.layer),
                        limits: self.state_limits,
                    }),
                    link: Some(link),
                };
                let run = run_script(&host, script_slug, script, spec.args.clone()).await;
                match run.outcome {
                    Ok(value) => match script_output_violation(script, &value) {
                        None => Body {
                            outcome: RunOutcome::Ok,
                            value: Some(value),
                            ..Body::default()
                        },
                        Some(error) => Body {
                            outcome: RunOutcome::Error,
                            failure: Some(crate::script::ScriptFailure::runtime(error.clone())),
                            error: Some(error),
                            ..Body::default()
                        },
                    },
                    Err(e) => Body {
                        outcome: RunOutcome::Error,
                        error: Some(e.to_string()),
                        failure: Some(script_failure(e)),
                        ..Body::default()
                    },
                }
            }
            ToolTarget::Method { .. } => {
                let name = CallName::Tool(spec.tool.clone());
                let resolved = super::dispatch::resolve(plan, None, &name);
                if let Ok((_, m)) = &resolved
                    && m.api_call.access == crate::model::Access::Write
                    && link.mark_write().await.is_err()
                {
                    return Body::error(RunOutcome::Error, WRITE_NOT_MARKED.to_owned());
                }
                let marked =
                    resolved.map(|(i, m)| link.in_flight.begin(vec![InFlightCall::of(i, m)]));
                let batch = run_batch(
                    plan,
                    &ctx,
                    &limits,
                    meter,
                    None,
                    vec![(name, spec.args.clone())],
                )
                .await;
                if let Ok(mut sink) = link.audit.lock() {
                    sink.extend(batch.entries.iter().cloned());
                }
                if let Ok(key) = marked {
                    link.in_flight.end(key);
                }
                link.publish_calls(&batch.entries);
                let outcome = batch_outcome(batch.status);
                let first = batch.entries.first();
                Body {
                    outcome,
                    value: first
                        .and_then(|e| e.outcome.dispatch_outcome())
                        .map(|o| o.value.clone()),
                    error: (outcome != RunOutcome::Ok)
                        .then(|| first.map(entry_error_string))
                        .flatten(),
                    ..Body::default()
                }
            }
            ToolTarget::Nested {
                endpoint,
                tool: inner,
            } => {
                self.nested_tool(spec, started, link, tool, endpoint, inner)
                    .await
            }
            ToolTarget::Command(slug) => {
                self.command_tool(spec, started, link, &credentials, slug)
                    .await
            }
            ToolTarget::Agent(slug) => {
                self.agent_tool(spec, started, link, &credentials, slug)
                    .await
            }
        }
    }
}

/// Why a `write` was not sent: its first-write mark could not be stored (R3/T7 fails closed).
pub(crate) const WRITE_NOT_MARKED: &str =
    "the write was not sent: recording the run's first write failed";

impl Body {
    pub(super) fn error(outcome: RunOutcome, message: String) -> Self {
        Body {
            outcome,
            error: Some(message),
            ..Body::default()
        }
    }
}

/// A script's value against its optional `output_schema` (Fáze 10): `Some(error)` when it does
/// not conform — the run fails `output_schema_violation`, like a command's.
pub(crate) fn script_output_violation(
    script: &crate::model::ScriptDef,
    value: &Value,
) -> Option<String> {
    let schema = script.output_schema.as_ref()?;
    crate::schema::output::validate(schema, value)
        .err()
        .map(|errs| format!("output_schema_violation: {}", errs.join("; ")))
}

fn script_failure(err: RunScriptError) -> crate::script::ScriptFailure {
    match err {
        RunScriptError::Args(e) => crate::script::ScriptFailure::runtime(format!("arguments: {e}")),
        RunScriptError::Script(f) => f,
    }
}
