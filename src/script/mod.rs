//! The Rune scripting layer — I1's script-facing half. A script never performs HTTP or touches
//! the database; its only capabilities are the host API in [`bindings`] (`api`/`api_many`/
//! `api_try` and `state_*`), each of which crosses to the run's task over a channel ([`bridge`])
//! and resolves through [`crate::runtime::dispatch`] or [`crate::store::StateStore`]. See
//! `bridge`'s module docs for exactly how I1 is enforced and why it lives there.
//!
//! [`run_script`] is the entry point: bind the script's declared params, then compile and run the
//! VM on a dedicated blocking thread (`spawn_blocking` + `Handle::block_on`, so a CPU-bound script
//! never occupies an async worker) while this task services the VM's host calls until it
//! finishes. A panic on that thread becomes a [`ScriptFailure`] rather than taking the process
//! down — `spawn_blocking`'s `JoinHandle` already turns a panic into an `Err`.
//!
//! **Budgets terminate; a script cannot intercept them.** The instruction budget and the memory
//! limit ([`engine`]) stop a VM that never yields. The run's wall clock is enforced twice: a
//! `timeout_at` watchdog around the VM future (effective whenever the script awaits), and the
//! bridge, which answers `Terminated` to any host call made after the deadline.
//!
//! Compilation happens once per run; a resolve-level cache of compiled units does not exist yet.

pub mod bindings;
mod bindings_runs;
pub mod bridge;
pub mod dates;
pub mod engine;
pub mod errors;
pub mod marshal;
pub mod regex_lib;
mod rune_engine;
pub mod serde_stdlib;
pub mod state;
pub mod text;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use chrono::{DateTime, Utc};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::model::{Param, ScriptDef, Slug};
use crate::resolve::EndpointPlan;
use crate::runtime::budget::BudgetMeter;
use crate::runtime::dispatch::DispatchContext;
use crate::runtime::fanout::ConcurrencyLimits;
use crate::runtime::partial::BatchEntry;
use crate::schema;

pub use errors::{RunScriptError, ScriptFailure, ScriptFailureKind};
pub use rune_engine::RuneEngine;
pub use state::StateAccess;

/// Everything a script run shares with the rest of its tool run —
/// [`crate::runtime::Executor::run`] builds these once per run and passes them through.
/// `state` is `None` when there is no database behind the run (unit tests).
pub struct ScriptHost<'a, 'b> {
    pub engine: Arc<dyn ScriptEngine>,
    pub plan: &'a EndpointPlan,
    pub ctx: &'a DispatchContext<'b>,
    pub limits: &'a ConcurrencyLimits,
    pub meter: &'a BudgetMeter,
    pub state: Option<StateAccess>,
    /// The run this script belongs to (its audit sink, events and child runs); `None` outside a
    /// server or CLI run (unit tests).
    pub link: Option<&'a crate::runtime::RunLink<'a>>,
}

/// The script-runner seam (design §11, *Vyměnitelné vrstvy*). An engine gets the script's
/// source, its bound params as JSON and the bridge sender; it must expose the host API contract
/// (`bindings::BINDING_NAMES`) over that sender and nothing else. [`RuneEngine`] is the only
/// implementation.
///
/// `run` is called on a dedicated blocking thread (`spawn_blocking`); `handle` lets an async VM
/// drive itself there.
pub trait ScriptEngine: Send + Sync + 'static {
    fn run(&self, job: ScriptJob, handle: &tokio::runtime::Handle) -> Result<Value, ScriptFailure>;
}

/// One script run as an engine sees it. Only JSON and the bridge sender — nothing that could
/// reach HTTP or the database directly (I1).
pub struct ScriptJob {
    pub source: String,
    /// Declared param names, in declaration order; each becomes a script variable.
    pub param_names: Vec<String>,
    pub params: BTreeMap<String, Value>,
    /// The run's wall-clock deadline, if it has one.
    pub deadline: Option<Instant>,
    /// Frozen for the run (`execution_start()`).
    pub execution_start: DateTime<Utc>,
    pub host: mpsc::UnboundedSender<bridge::HostCall>,
    /// What `event()` returns: the hook delivery or schedule firing (Fáze 3); `None` → `()`.
    pub event: Option<Arc<Value>>,
}

/// The engine every run uses today.
pub fn default_engine() -> Arc<dyn ScriptEngine> {
    Arc::new(RuneEngine)
}

/// A finished script run: what it returned (or why it failed), plus every upstream call it made
/// along the way so the recorder can write a `run_calls` row for each. Calls are kept on failure
/// too — an uncaught `api()` error is exactly the run whose calls someone needs to see.
#[derive(Debug)]
pub struct ScriptRun {
    pub outcome: Result<Value, RunScriptError>,
    pub calls: Vec<BatchEntry>,
}

/// Runs `script` against `args`. Argument binding happens first, against the script's own
/// declared params — a caller-side mismatch is [`RunScriptError::Args`], distinct from the
/// script itself misbehaving ([`RunScriptError::Script`]).
pub async fn run_script(
    host: &ScriptHost<'_, '_>,
    caller_script: &Slug,
    script: &ScriptDef,
    args: Value,
) -> ScriptRun {
    let params = match scope_args(&script.params, &args) {
        Ok(params) => params,
        Err(e) => {
            return ScriptRun {
                outcome: Err(RunScriptError::Args(e)),
                calls: Vec::new(),
            };
        }
    };

    let (tx, rx) = mpsc::unbounded_channel::<bridge::HostCall>();
    let job = ScriptJob {
        source: script.source.clone(),
        param_names: script.params.iter().map(|p| p.name.clone()).collect(),
        params,
        deadline: wall_clock_deadline(host.meter),
        execution_start: host.meter.execution_start(),
        host: tx,
        event: host
            .link
            .and_then(|l| l.run)
            .and_then(|(_, spec, _)| spec.trigger.as_ref())
            .map(|t| Arc::clone(&t.event)),
    };
    let engine = Arc::clone(&host.engine);
    let handle = tokio::runtime::Handle::current();
    let join = tokio::task::spawn_blocking(move || engine.run(job, &handle));

    let local = Mutex::new(Vec::new());
    let audit = host.link.map_or(&local, |l| l.audit);
    bridge::service(rx, host, caller_script, audit).await;
    let calls = audit.lock().map(|c| c.clone()).unwrap_or_default();

    let outcome = match join.await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(failure)) => Err(RunScriptError::Script(failure)),
        Err(join_err) => Err(RunScriptError::Script(ScriptFailure::panic(
            join_err.to_string(),
        ))),
    };
    ScriptRun { outcome, calls }
}

/// Binds `args` against the script's own params, then gives **every** declared param a value:
/// one the caller omitted with no `default` is bound as `null`, i.e. `()` in the script. Every
/// param becomes a local variable through the compile prelude, so leaving one unbound would make
/// a script unable to tell "omitted" apart from an explicit sentinel value.
fn scope_args(
    params: &[Param],
    args: &Value,
) -> Result<BTreeMap<String, Value>, schema::ValidationError> {
    let mut bound = schema::bind_args(params, args)?;
    for p in params {
        bound.entry(p.name.clone()).or_insert(Value::Null);
    }
    Ok(bound)
}

/// A snapshot `Instant` deadline taken once, up front. [`BudgetMeter`] can't cross into
/// `spawn_blocking`'s `'static` closure by reference, so this is the one value pulled out of it
/// that can: the watchdog only needs "when does the run's wall clock pass", never the meter's
/// other axes (calls/bytes/pages stay on the async side, in [`bridge`]).
fn wall_clock_deadline(meter: &BudgetMeter) -> Option<Instant> {
    match meter.remaining_time() {
        Ok(Some(remaining)) => Some(Instant::now() + remaining),
        Ok(None) => None,
        // Already expired: an instant in the past makes the watchdog fire immediately.
        Err(_) => Some(Instant::now()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ParamLocation, ParamType};
    use serde_json::json;

    fn local(name: &str, required: bool, default: Option<Value>) -> Param {
        Param {
            name: name.to_owned(),
            location: ParamLocation::Local,
            ty: ParamType::String,
            required,
            default,
            fixed: None,
            enum_values: None,
            description: None,
            position: 0,
        }
    }

    #[test]
    fn an_omitted_optional_param_without_default_is_bound_as_null() {
        let params = [
            local("given", false, None),
            local("omitted", false, None),
            local("defaulted", false, Some(json!("d"))),
        ];
        let vars = scope_args(&params, &json!({"given": "g"})).expect("binds");
        assert_eq!(
            vars.into_iter().collect::<Vec<_>>(),
            vec![
                ("defaulted".to_owned(), json!("d")),
                ("given".to_owned(), json!("g")),
                ("omitted".to_owned(), Value::Null),
            ]
        );
    }

    #[test]
    fn a_missing_required_param_is_still_refused() {
        let params = [local("must", true, None)];
        assert!(scope_args(&params, &json!({})).is_err());
    }
}
