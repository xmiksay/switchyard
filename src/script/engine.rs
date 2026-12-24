//! The sandboxed Rune engine: which modules a script can see, how its source is compiled, and the
//! limits it runs under.
//!
//! **Sandbox.** The context is `Context::with_config(false)` — Rune's default modules without the
//! stdout/stderr printing functions — plus this crate's own stdlib and host API. Rune's default
//! modules have no filesystem, network, process, environment, clock or randomness; the separate
//! `rune-modules` crate that does is not a dependency. `print`/`println`/`dbg` exist but go to
//! `tracing` at `DEBUG`, never to a model's context or a run's audit body. Compilation uses a
//! no-op source loader, so `mod foo;` cannot read a file. The golden probe in [`tests`] pins
//! which names resolve.
//!
//! **Limits.** [`MAX_INSTRUCTIONS`] (Rune's instruction budget) stops a runaway loop
//! deterministically, [`MAX_MEMORY_BYTES`] (Rune's allocation limit) stops a runaway allocation,
//! and `script::run_script`'s watchdog enforces the run's wall clock. All three stop the VM with
//! an error a script cannot intercept.
//!
//! **Parameters.** A script is compiled as a function body (Rune's script mode). Its declared
//! params become ordinary local variables through a one-line prelude
//! (`let name = __sy_param("name");`), so a typo of a param name is a compile error. Positions in
//! errors are reported against the script's own source, with the prelude subtracted.

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use rune::alloc::limit;
use rune::ast::Spanned;
use rune::compile::NoopSourceLoader;
use rune::diagnostics::{Diagnostic, FatalDiagnosticKind};
use rune::runtime::{InstAddress, Memory, Output, RuntimeContext, VmError, VmResult, budget};
use rune::{
    Context, ContextError, Diagnostics, Hash, Module, Options, Source, Sources, Unit, Value, Vm,
};
use serde_json::Value as Json;

use super::bindings::{self, Host};
use super::errors::{ScriptFailure, ScriptFailureKind};
use super::marshal::{self, MarshalError};
use super::{dates, regex_lib, serde_stdlib, text};

/// Rune VM instructions one run may execute.
pub const MAX_INSTRUCTIONS: usize = 10_000_000;
/// Bytes the VM may hold allocated at once.
pub const MAX_MEMORY_BYTES: usize = 32 * 1024 * 1024;

/// Builds the context a script compiles and runs against. `host` is `None` only for tests of the
/// pure stdlib; a real run always has the bridge. `params` backs `__sy_param`.
pub fn build_context(
    host: Option<Host>,
    execution_start: DateTime<Utc>,
    params: BTreeMap<String, Json>,
) -> Result<Context, ContextError> {
    let mut context = Context::with_config(false)?;
    context.install(io_module()?)?;

    let mut module = Module::new();
    dates::register(&mut module, execution_start)?;
    serde_stdlib::register(&mut module)?;
    regex_lib::register(&mut module)?;
    text::register(&mut module)?;
    module
        .function("__sy_param", move |name: String| -> VmResult<Value> {
            match marshal::to_value(params.get(&name).unwrap_or(&Json::Null)) {
                Ok(v) => VmResult::Ok(v),
                Err(e) => VmResult::panic(format!("binding parameter {name:?}: {e}")),
            }
        })
        .build()?;
    if let Some(host) = host {
        bindings::register(&mut module, host)?;
    }
    context.install(module)?;
    Ok(context)
}

/// `::std::io::{print, println, dbg}` routed to `tracing` — a script must not be able to use
/// stdout as a side channel around projection and redaction.
fn io_module() -> Result<Module, ContextError> {
    let mut module = Module::with_crate_item("std", ["io"])?;
    module
        .function("print", |m: &str| {
            tracing::debug!(target: "switchyard::script", "{m}");
        })
        .build()?;
    module
        .function("println", |m: &str| {
            tracing::debug!(target: "switchyard::script", "{m}");
        })
        .build()?;
    module
        .raw_function(
            "dbg",
            |stack: &mut dyn Memory, _: InstAddress, _: usize, out: Output| {
                rune::vm_try!(out.store(stack, ()));
                VmResult::Ok(())
            },
        )
        .build()?;
    Ok(module)
}

/// A compiled script plus the prelude length its error positions are shifted by.
pub struct Compiled {
    pub unit: Arc<Unit>,
    pub prelude_len: usize,
}

fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Compiles `source` as a function body with `params` bound as locals.
pub fn compile(
    context: &Context,
    source: &str,
    params: &[String],
) -> Result<Compiled, ScriptFailure> {
    let compile_err =
        |msg: String| ScriptFailure::at_offset(source, ScriptFailureKind::Compile, msg, None);
    let mut prelude = String::new();
    for name in params {
        if !is_identifier(name) {
            return Err(compile_err(format!(
                "parameter name {name:?} is not a valid script identifier"
            )));
        }
        prelude.push_str(&format!("let {name} = __sy_param(\"{name}\"); "));
    }
    prelude.push('\n');
    let full = format!("{prelude}{source}");

    let mut sources = Sources::new();
    let src = Source::memory(&full).map_err(|e| compile_err(e.to_string()))?;
    sources
        .insert(src)
        .map_err(|e| compile_err(e.to_string()))?;
    let mut diagnostics = Diagnostics::without_warnings();
    let mut options = Options::default();
    options.script(true);
    let mut loader = NoopSourceLoader::default();
    let built = rune::prepare(&mut sources)
        .with_context(context)
        .with_diagnostics(&mut diagnostics)
        .with_options(&options)
        .with_source_loader(&mut loader)
        .build();
    match built {
        Ok(unit) => Ok(Compiled {
            unit: Arc::new(unit),
            prelude_len: prelude.len(),
        }),
        Err(_) => Err(first_fatal(&diagnostics, source, prelude.len())),
    }
}

fn first_fatal(diagnostics: &Diagnostics, source: &str, prelude_len: usize) -> ScriptFailure {
    for d in diagnostics.diagnostics() {
        if let Diagnostic::Fatal(fatal) = d {
            let offset = match fatal.kind() {
                FatalDiagnosticKind::CompileError(e) => {
                    e.span().start.into_usize().checked_sub(prelude_len)
                }
                _ => None,
            };
            return ScriptFailure::at_offset(
                source,
                ScriptFailureKind::Compile,
                fatal.kind().to_string(),
                offset,
            );
        }
    }
    ScriptFailure::at_offset(
        source,
        ScriptFailureKind::Compile,
        "compilation failed",
        None,
    )
}

/// Executes a compiled script to completion under the instruction and memory limits. The
/// returned future is not `Send`; `script::run_script` drives it on a dedicated blocking thread.
pub async fn execute(runtime: Arc<RuntimeContext>, unit: Arc<Unit>) -> Result<Value, VmError> {
    let run = async move {
        let mut vm = Vm::new(runtime, unit);
        let mut execution = vm.execute(Hash::EMPTY, ())?;
        execution.async_complete().await.into_result()
    };
    budget::with(MAX_INSTRUCTIONS, limit::with(MAX_MEMORY_BYTES, run)).await
}

/// Classifies a VM error: the two limits are terminations, everything else a runtime error
/// located through the unit's debug info.
pub fn vm_failure(error: &VmError, source: &str, prelude_len: usize) -> ScriptFailure {
    let message = error.to_string();
    if message.contains("Halted for unexpected reason `limited`") {
        return ScriptFailure::terminated(format!(
            "budget exceeded: instructions (limit {MAX_INSTRUCTIONS})"
        ));
    }
    if message.contains("Failed to allocate") {
        return ScriptFailure::terminated(format!(
            "memory limit exceeded (limit {MAX_MEMORY_BYTES} bytes)"
        ));
    }
    let offset = error.first_location().and_then(|loc| {
        let inst = loc.unit.debug_info()?.instruction_at(loc.ip)?;
        inst.span.start.into_usize().checked_sub(prelude_len)
    });
    ScriptFailure::at_offset(source, ScriptFailureKind::Runtime, message, offset)
}

/// A top-level `Ok(v)` is `v`; a top-level `Err(e)` fails the run with `e`'s message.
pub fn finish(value: Value) -> Result<Json, ScriptFailure> {
    let value = match rune::from_value::<Result<Value, Value>>(value.clone()) {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => return Err(ScriptFailure::runtime(error_message(&e))),
        Err(_) => value,
    };
    marshal::to_json(&value).map_err(|e| match e {
        // Same promise as the VM's own memory limit: an oversized value terminates the run.
        MarshalError::TooLarge => ScriptFailure::terminated(format!("script return value: {e}")),
        _ => ScriptFailure::runtime(format!("script return value: {e}")),
    })
}

fn error_message(e: &Value) -> String {
    match marshal::to_json(e) {
        Ok(Json::String(s)) => s,
        Ok(Json::Object(o)) => match (o.get("kind"), o.get("message")) {
            (Some(Json::String(k)), Some(Json::String(m))) => format!("{k}: {m}"),
            (_, Some(Json::String(m))) => m.clone(),
            _ => Json::Object(o).to_string(),
        },
        Ok(other) => other.to_string(),
        Err(_) => format!("script returned Err({})", e.type_info()),
    }
}

/// Compiles and runs `source` with no host bridge and no params, synchronously. Only for unit
/// tests of the stdlib and the limits.
#[cfg(test)]
pub fn eval_for_test(source: &str) -> Result<Json, ScriptFailure> {
    let context = build_context(None, Utc::now(), BTreeMap::new())
        .map_err(|e| ScriptFailure::panic(e.to_string()))?;
    let compiled = compile(&context, source, &[])?;
    let runtime = Arc::new(
        context
            .runtime()
            .map_err(|e| ScriptFailure::panic(e.to_string()))?,
    );
    let value = futures::executor::block_on(execute(runtime, compiled.unit))
        .map_err(|e| vm_failure(&e, source, compiled.prelude_len))?;
    finish(value)
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
