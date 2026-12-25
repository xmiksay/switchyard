//! [`RuneEngine`]: the Rune implementation of [`super::ScriptEngine`].

use std::sync::{Arc, Mutex};

use serde_json::Value;

use super::{ScriptEngine, ScriptFailure, ScriptJob, bindings, engine};

/// Rune, pinned exactly (`rune = "=0.14.2"`). Rune values are not `Send`, so the context, the
/// compiled unit and every value the script produces are created and dropped on the blocking
/// thread `run` is called on; only JSON and [`ScriptFailure`] cross back.
#[derive(Debug, Clone, Copy, Default)]
pub struct RuneEngine;

impl ScriptEngine for RuneEngine {
    fn run(&self, job: ScriptJob, handle: &tokio::runtime::Handle) -> Result<Value, ScriptFailure> {
        let host = bindings::Host {
            tx: job.host,
            terminated: Arc::new(Mutex::new(None)),
            event: job.event,
        };
        let terminated = Arc::clone(&host.terminated);
        let context = engine::build_context(Some(host), job.execution_start, job.params)
            .map_err(|e| ScriptFailure::panic(format!("building the script context: {e}")))?;
        let compiled = engine::compile(&context, &job.source, &job.param_names)?;
        let runtime = context
            .runtime()
            .map_err(|e| ScriptFailure::panic(format!("building the script runtime: {e}")))?;
        // The context holds the host functions (and so the bridge sender); dropping it here lets
        // the bridge close as soon as the VM finishes.
        drop(context);

        let vm = engine::execute(Arc::new(runtime), compiled.unit);
        let deadline = job.deadline;
        let result = handle.block_on(async move {
            match deadline {
                Some(at) => tokio::time::timeout_at(at.into(), vm).await.ok(),
                None => Some(vm.await),
            }
        });
        match result {
            None => Err(ScriptFailure::terminated("budget exceeded: wall_clock")),
            Some(Ok(value)) => engine::finish(value),
            Some(Err(error)) => {
                let reason = terminated.lock().ok().and_then(|mut cell| cell.take());
                Err(match reason {
                    Some(reason) => ScriptFailure::terminated(reason),
                    None => engine::vm_failure(&error, &job.source, compiled.prelude_len),
                })
            }
        }
    }
}
