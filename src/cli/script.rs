//! `switchyard script run <script_slug> --arg k=v ... [--endpoint <slug>]` — the script-composing
//! sibling of `cli::call`. See that module's own doc for why [`execute`] doesn't call
//! [`crate::runtime::Executor::run_tool`] directly: `RunResult` never exposes the per-call
//! breakdown a composed script needs to be debuggable, but [`crate::script::ScriptRun::calls`]
//! does, so this assembles the same building blocks `run_tool`'s script branch uses
//! (`RunCredentials`, [`ConcurrencyLimits`], [`BudgetMeter`], [`crate::script::run_script`],
//! [`recorder::record`]) directly — and, same reasoning as `cli::call`, is why `execute` (not
//! `run`) is what `tests/cli.rs` drives.

use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;
use uuid::Uuid;

use crate::credential::Delegation;
use crate::http::{SsrfPolicy, UpstreamPool};
use crate::model::Slug;
use crate::resolve::EndpointPlan;
use crate::resolve::plan::ToolTarget;
use crate::runtime::budget::BudgetMeter;
use crate::runtime::credentials::{Minter, RunCredentials};
use crate::runtime::dispatch::DispatchContext;
use crate::runtime::fanout::ConcurrencyLimits;
use crate::runtime::partial::BatchEntry;
use crate::runtime::recorder::{self, RunRecord};
use crate::script::{RunScriptError, ScriptFailure};
use crate::store::{RunCaller, RunCallerKind, RunOutcome, Stores};

use super::call::{self, CALLER_ID, MAX_REDIRECTS};
use crate::model::StateLimits;

/// One script run, ready for a CLI to print: the recorded run's id and status, the returned
/// value (on success), the per-call breakdown the script's own `api()`/`api_many()` calls made
/// (in input order, kept on failure too — empty only when the script never got far enough to
/// make any), and — on failure — the [`RunScriptError`] itself, so a caller can tell a bad
/// argument apart from a script that ran and threw.
#[derive(Debug)]
pub struct ScriptOutcome {
    pub run_id: Uuid,
    pub status: RunOutcome,
    pub value: Option<Value>,
    pub calls: Vec<BatchEntry>,
    pub error: Option<RunScriptError>,
}

/// Runs `name` (a script tool) once against `plan` and records the run. See the module doc for
/// why this — not `Executor::run_tool` — is what both `run` and `tests/cli.rs` call.
pub async fn execute(
    stores: &Stores,
    pool: &UpstreamPool,
    policy: SsrfPolicy,
    plan: &EndpointPlan,
    name: &str,
    args: Value,
    state_limits: StateLimits,
) -> Result<ScriptOutcome> {
    let tool = plan
        .tool(name)
        .ok_or_else(|| anyhow!("no such tool {name:?} on endpoint {:?}", plan.slug.as_str()))?;
    let script_slug: &Slug = match &tool.target {
        ToolTarget::Script(slug) => slug,
        ToolTarget::Method { .. } => {
            bail!("{name:?} is an api_call, not a script — use `switchyard call` instead")
        }
        ToolTarget::Nested { endpoint, .. } => {
            bail!("{name:?} is a tool of nested endpoint {endpoint:?}; run it there")
        }
    };
    // `tool.target` was resolved from `plan.tools`, which `resolve::build_plan` only ever
    // populates from `plan.scripts`' own keys — this can only be absent if that invariant
    // breaks, so this errors rather than indexing/unwrapping into a panic.
    let script = plan.scripts.get(script_slug).ok_or_else(|| {
        anyhow!("internal: {script_slug} resolved as a tool but is absent from plan.scripts")
    })?;

    // Shell input is text; `parse_args` had to guess a JSON type before the parameter list was
    // known. Now that it is, narrow that guess back where it over-reached.
    let args = match &args {
        Value::Object(map) => {
            let mut map = map.clone();
            crate::cli::retype_args_for_params(&script.params, &mut map);
            Value::Object(map)
        }
        _ => args,
    };

    // The CLI has no user, so no delegation: a delegated instance fails `no_user_assertion`.
    let credentials = RunCredentials::new(
        std::sync::Arc::new(Minter::offline()),
        Some(stores.clone()),
        Delegation::None,
    );
    let ctx = DispatchContext {
        pool,
        policy: &policy,
        credentials: &credentials,
        max_redirects: MAX_REDIRECTS,
    };
    let limits = ConcurrencyLimits::build(plan, tool.budgets.max_concurrency);
    let meter = BudgetMeter::new(tool.budgets);

    let host = crate::script::ScriptHost {
        engine: crate::script::default_engine(),
        plan,
        ctx: &ctx,
        limits: &limits,
        meter: &meter,
        state: Some(crate::script::StateAccess {
            store: stores.state(),
            scope: plan.scope,
            layer: plan.draft.as_ref().map(|d| d.layer),
            limits: state_limits,
        }),
        link: None,
    };
    let script_result = crate::script::run_script(&host, script_slug, script, args.clone()).await;

    let calls = script_result.calls;
    let (status, value, error) = match script_result.outcome {
        Ok(value) => (RunOutcome::Ok, Some(value), None),
        Err(e) => (RunOutcome::Error, None, Some(e)),
    };

    let run_id = recorder::record(
        stores,
        RunRecord {
            plan,
            tool,
            // Same reasoning as `cli::call`'s own site: a CLI invocation is the trusted local
            // operator, never a token/session/OAuth caller.
            caller: RunCaller {
                kind: RunCallerKind::Cli,
                id: CALLER_ID.to_owned(),
                user_id: None,
                token_id: None,
            },
            delegation: &Delegation::None,
            args,
            output_redacted: value.clone(),
            outcome: status,
            entries: &calls,
            meter: &meter,
            elapsed: None,
        },
    )
    .await
    .context("recording the run")?;

    Ok(ScriptOutcome {
        run_id,
        status,
        value,
        calls,
        error,
    })
}

pub async fn run(name: &str, arg_pairs: &[String], endpoint: Option<&str>) -> Result<()> {
    let args = Value::Object(crate::cli::parse_args(arg_pairs)?);
    let (stores, pool, policy, plan) = call::setup(endpoint).await?;
    let state_limits = crate::config::Config::from_env()?.state;
    let outcome = execute(&stores, &pool, policy, &plan, name, args, state_limits).await?;

    println!("run_id: {}", outcome.run_id);
    println!("status: {}", call::status_label(outcome.status));

    if !outcome.calls.is_empty() {
        println!("\ncalls (input order):");
        for entry in &outcome.calls {
            println!("  {}", call::format_call_entry(entry));
        }
    }

    match &outcome.error {
        None => {
            println!("\n{}", call::render(outcome.value.as_ref()));
            Ok(())
        }
        Some(RunScriptError::Args(e)) => {
            bail!("run {} did not succeed: bad arguments: {e}", outcome.run_id);
        }
        Some(RunScriptError::Script(failure)) => {
            print_script_failure(failure);
            bail!(
                "run {} did not succeed: script {:?}: {}",
                outcome.run_id,
                failure.kind,
                failure.message
            );
        }
    }
}

/// Prints a `ScriptFailure`'s line, column and caret-annotated source snippet — what makes a
/// script debuggable from the terminal instead of just "it failed".
fn print_script_failure(failure: &ScriptFailure) {
    eprintln!("\nscript failed ({:?}): {}", failure.kind, failure.message);
    match (failure.line, failure.column) {
        (Some(line), Some(column)) => eprintln!("  at line {line}, column {column}"),
        (Some(line), None) => eprintln!("  at line {line}"),
        (None, _) => {}
    }
    if let Some(snippet) = &failure.snippet {
        eprintln!("{snippet}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::ScriptFailureKind;

    #[test]
    fn print_script_failure_does_not_panic_with_no_position_info() {
        // Exercises the (None, _) arm; the real assertion is "this returns" (stderr isn't
        // capturable here without adding a stdout/stderr redirection dependency for one test).
        print_script_failure(&ScriptFailure {
            kind: ScriptFailureKind::Runtime,
            message: "boom".into(),
            line: None,
            column: None,
            snippet: None,
        });
    }
}
