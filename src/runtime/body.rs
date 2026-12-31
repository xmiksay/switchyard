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
    /// The run-level error's `kind` when the body knows one better than its script failure's.
    pub(crate) kind: Option<Box<str>>,
    /// `error` is the run's one api_call's own failure, already an item of `runs.errors`.
    pub(crate) error_in_calls: bool,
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
            kind: None,
            error_in_calls: false,
        }
    }
}

impl Executor {
    pub(super) async fn body(&self, spec: &RunSpec, started: &Started, link: &RunLink<'_>) -> Body {
        let plan = &*spec.plan;
        let Some(tool) = plan.tool(&spec.tool) else {
            return Body {
                kind: Some("unknown_tool".into()),
                ..Body::error(RunOutcome::Error, format!("unknown tool {:?}", spec.tool))
            };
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
                            kind: Some("output_schema_violation".into()),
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
                    return Body {
                        kind: Some("write_not_marked".into()),
                        ..Body::error(RunOutcome::Error, WRITE_NOT_MARKED.to_owned())
                    };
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
                    error_in_calls: outcome != RunOutcome::Ok && first.is_some(),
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

    /// The run-level entry of `runs.errors` (`{kind, message}`, no `index`) for a failed body:
    /// a job's verdict (its `exec.error_kind`), a script's failure (its kind, or the body's own —
    /// `output_schema_violation`, `write_not_marked`), a nested tool's. The message is the one
    /// the caller and the run detail already show. `None` when nothing failed, or when the error
    /// is the run's one api_call's own, already an item of `errors[]`.
    pub(super) fn run_level_error(&self) -> Option<Value> {
        let message = self.error.as_ref()?;
        if self.error_in_calls {
            return None;
        }
        let kind = match &self.exec {
            Some(exec) => exec.get("error_kind").cloned().unwrap_or(Value::Null),
            None => self
                .kind
                .as_deref()
                .map(Value::from)
                .or_else(|| {
                    self.failure
                        .as_ref()
                        .and_then(|f| serde_json::to_value(f.kind).ok())
                })
                .unwrap_or(Value::Null),
        };
        let message = crate::agent::chat::cut_marked(message, MAX_ERROR_MESSAGE_BYTES, TRUNCATED);
        Some(serde_json::json!({"kind": kind, "message": message}))
    }
}

/// The most bytes of a run-level error's `message` kept in `runs.errors` (its mark included): a
/// script's `Err` can carry any text, and the Errors list reads and searches it.
const MAX_ERROR_MESSAGE_BYTES: usize = 64 * 1024;
const TRUNCATED: &str = "… (truncated)";

/// A script's value against its `output_schema` (Fáze 10, mandatory since Fáze 11): `Some(error)` when it does
/// not conform — the run fails `output_schema_violation`, like a command's.
pub(crate) fn script_output_violation(
    script: &crate::model::ScriptDef,
    value: &Value,
) -> Option<String> {
    crate::schema::output::validate(&script.output_schema, value)
        .err()
        .map(|errs| format!("output_schema_violation: {}", errs.join("; ")))
}

fn script_failure(err: RunScriptError) -> crate::script::ScriptFailure {
    match err {
        RunScriptError::Args(e) => crate::script::ScriptFailure::runtime(format!("arguments: {e}")),
        RunScriptError::Script(f) => f,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::script::ScriptFailure;

    #[test]
    fn every_failed_body_has_one_run_level_error() {
        assert_eq!(
            Body::default().run_level_error(),
            None,
            "no error, no entry"
        );
        let script = Body {
            failure: Some(ScriptFailure::runtime("boom")),
            ..Body::error(RunOutcome::Error, "Runtime: boom".into())
        };
        assert_eq!(
            script.run_level_error(),
            Some(json!({"kind": "runtime", "message": "Runtime: boom"}))
        );
        let schema = Body {
            kind: Some("output_schema_violation".into()),
            failure: Some(ScriptFailure::runtime("x")),
            ..Body::error(RunOutcome::Error, "output_schema_violation: x".into())
        };
        assert_eq!(
            schema.run_level_error().map(|e| e["kind"].clone()),
            Some(json!("output_schema_violation"))
        );
        let job = crate::runtime::job_result::refused("missing_var", RunOutcome::Error, "no X");
        assert_eq!(
            job.run_level_error(),
            Some(json!({"kind": "missing_var", "message": "no X"}))
        );
        let bare = Body::error(RunOutcome::Error, "nested endpoint gone".into());
        assert_eq!(
            bare.run_level_error().map(|e| e["kind"].clone()),
            Some(Value::Null)
        );
        let method = Body {
            error_in_calls: true,
            ..Body::error(RunOutcome::Error, "upstream 500".into())
        };
        assert_eq!(method.run_level_error(), None, "the item already names it");
    }

    #[test]
    fn a_run_level_message_is_capped() {
        let long = Body::error(RunOutcome::Error, "é".repeat(MAX_ERROR_MESSAGE_BYTES));
        let entry = long.run_level_error().unwrap_or_default();
        let message = entry["message"].as_str().unwrap_or_default();
        assert!(
            message.len() <= MAX_ERROR_MESSAGE_BYTES,
            "{}",
            message.len()
        );
        assert!(message.ends_with(TRUNCATED));
        let short = Body::error(RunOutcome::Error, "x".repeat(MAX_ERROR_MESSAGE_BYTES));
        let entry = short.run_level_error().unwrap_or_default();
        assert_eq!(
            entry["message"].as_str().map(str::len),
            Some(MAX_ERROR_MESSAGE_BYTES)
        );
    }
}
