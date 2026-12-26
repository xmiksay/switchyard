//! The run's side of the script host bridge. The Rune VM runs on its own blocking thread (see
//! `script::mod`); every host call — `api`/`api_many`/`api_try` and the `state_*` family —
//! crosses over an `mpsc::UnboundedSender<HostCall>` and awaits a `oneshot` reply serviced here,
//! on the task that owns the run's plan, dispatch context, limits and budget meter. Nothing the
//! VM thread holds can reach HTTP or the database directly.
//!
//! **I1 is enforced here, not in `script::bindings`'s registration.** [`dispatch::resolve`] is
//! the only place a script-supplied name is checked against the endpoint's declared allowlist,
//! and it's the exact function `runtime::dispatch::dispatch` itself calls to find the api_call —
//! one place to audit, and it's the place that actually resolves the call, not a duplicate check
//! that could drift from it.

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::model::Slug;
use crate::runtime::budget::BudgetAxis;
use crate::runtime::dispatch::{self, CallName};
use crate::runtime::error_object;
use crate::runtime::inflight::InFlightCall;
use crate::runtime::partial::{BatchEntry, BatchStatus, ItemOutcome, run_batch};
use std::sync::Mutex;

use super::state::{StateCall, StateHost};

/// A script-authoring cap on a single `api_many()` call — independent of the run's own dynamic
/// call budget ([`BudgetMeter`]). A batch this large is a property of the script, not of the
/// upstream, so it's refused outright (a throw) rather than folded into the per-item budget-trip
/// machinery `run_batch` already provides.
pub const MAX_BATCH: usize = 500;

/// Everything the VM can ask of its host.
pub enum HostCall {
    Api(BindingCall),
    State(StateCall),
    Endpoint(EndpointCall),
    Command(CommandCall),
    Agent(AgentCall),
}

/// One `agent(name, #{prompt?, skill?, vars?})`, `agent_status(id)` (Fáze 7) or
/// `agent_send(id, text)` (Fáze 8) crossing the bridge.
pub struct AgentCall {
    pub op: AgentOp,
    pub reply: oneshot::Sender<BridgeReply>,
}

pub enum AgentOp {
    Start {
        agent: String,
        args: Value,
    },
    Status {
        run_id: String,
    },
    /// `agent_send(session_id, text)` (Fáze 8).
    Send {
        session_id: String,
        text: String,
    },
}

/// One `command(slug, args)` crossing the bridge (Fáze 4).
pub struct CommandCall {
    pub command: String,
    pub args: Value,
    pub reply: oneshot::Sender<BridgeReply>,
}

/// One `endpoint(name, tool, args)` crossing the bridge (roadmap 2d).
pub struct EndpointCall {
    pub endpoint: String,
    pub tool: String,
    pub args: Value,
    pub reply: oneshot::Sender<BridgeReply>,
}

/// One `api`/`api_many`/`api_try` invocation crossing the bridge. `batch` has length 1 for
/// `api`/`api_try`; `api_many` sends the whole list at once so it becomes a single
/// [`run_batch`] call — the shared budget/fan-out machinery, not a loop of single calls.
pub struct BindingCall {
    pub instance: String,
    pub method: String,
    pub batch: Vec<Value>,
    pub reply: oneshot::Sender<BridgeReply>,
}

pub enum BridgeReply {
    /// One JSON object per batch item, in input order: `{"ok","index","value"|"error"}` — `value`
    /// present iff `ok`, `error` iff not. Never empty when `Entries` is returned.
    Entries(Vec<Value>),
    /// A `state_*` operation's successful result.
    Value(Value),
    /// A script-authoring bug (a name outside I1's allowlist, an unknown api_call, a batch over
    /// [`MAX_BATCH`]) or a refused `state_*` operation. Every binding returns it as `Err(..)` —
    /// even `api_try`/`api_many`, since these are bugs in the script text, not per-item
    /// properties of the upstream. Carries the same tagged error object a per-item failure does
    /// ([`crate::runtime::error_object`]).
    Refused(Value),
    /// The run's own wall-clock budget was already exhausted by the time this call was serviced.
    /// `script::bindings` turns this into a VM error the script cannot intercept, recording the
    /// reason so the run reports [`super::ScriptFailureKind::Terminated`].
    Terminated(String),
}

/// Services `rx` until every [`HostCall`] sender has dropped — which happens only once the VM
/// thread's context (and every registered host function holding a sender clone) has itself been
/// dropped, i.e. once the script has finished running. Never aborted from outside: the
/// wall-clock cap is enforced by the VM thread's watchdog plus this module's own
/// `AllFailedOnBudget(WallClock)` and `remaining_time()` checks, not by dropping this task.
pub async fn service(
    mut rx: mpsc::UnboundedReceiver<HostCall>,
    host: &super::ScriptHost<'_, '_>,
    caller_script: &Slug,
    audit: &Mutex<Vec<BatchEntry>>,
) {
    let state = StateHost::new(host.state.as_ref(), host.meter);
    while let Some(call) = rx.recv().await {
        // The VM thread may have already given up waiting (engine unwinding) — a closed reply
        // channel is not this loop's problem to report.
        match call {
            HostCall::Api(call) => {
                let reply = service_one(host, caller_script, &call, audit).await;
                let _ = call.reply.send(reply);
            }
            HostCall::State(call) => {
                let reply = state.service(call.op).await;
                let _ = call.reply.send(reply);
            }
            HostCall::Endpoint(call) => {
                let reply = match host.link {
                    Some(link) => match crate::runtime::child::script_endpoint(
                        link,
                        host.plan,
                        host.meter,
                        caller_script,
                        &call.endpoint,
                        &call.tool,
                        call.args,
                    )
                    .await
                    {
                        Ok(value) => BridgeReply::Value(value),
                        Err(error) => BridgeReply::Refused(error),
                    },
                    None => BridgeReply::Refused(error_object::refusal(
                        "unsupported",
                        "endpoint() is only available inside a run",
                    )),
                };
                let _ = call.reply.send(reply);
            }
            HostCall::Agent(call) => {
                let reply = match host.link {
                    Some(link) => match crate::runtime::script_agent::serve(
                        link,
                        host.plan,
                        host.meter,
                        caller_script,
                        call.op,
                    )
                    .await
                    {
                        Ok(value) => BridgeReply::Value(value),
                        Err(error) => BridgeReply::Refused(error),
                    },
                    None => BridgeReply::Refused(error_object::refusal(
                        "unsupported",
                        "agent() is only available inside a run",
                    )),
                };
                let _ = call.reply.send(reply);
            }
            HostCall::Command(call) => {
                let reply = match host.link {
                    Some(link) => match crate::runtime::script_command::script_command(
                        link,
                        host.plan,
                        host.meter,
                        caller_script,
                        &call.command,
                        call.args,
                    )
                    .await
                    {
                        Ok(value) => BridgeReply::Value(value),
                        Err(error) => BridgeReply::Refused(error),
                    },
                    None => BridgeReply::Refused(error_object::refusal(
                        "unsupported",
                        "command() is only available inside a run",
                    )),
                };
                let _ = call.reply.send(reply);
            }
        }
    }
}

async fn service_one(
    host: &super::ScriptHost<'_, '_>,
    caller_script: &Slug,
    call: &BindingCall,
    audit: &Mutex<Vec<BatchEntry>>,
) -> BridgeReply {
    let (plan, meter) = (host.plan, host.meter);
    if call.batch.len() > MAX_BATCH {
        return BridgeReply::Refused(error_object::refusal(
            "batch_too_large",
            &format!(
                "api_many: batch of {} exceeds the maximum of {MAX_BATCH}",
                call.batch.len()
            ),
        ));
    }
    // The pure, no-I/O half of I1: an instance outside the script's manifest, or a method its
    // instance does not offer under this endpoint's write ceiling, can never reach `run_batch`.
    let name = CallName::Method {
        instance: call.instance.clone(),
        method: call.method.clone(),
    };
    let (marker, writes) = match dispatch::resolve(plan, Some(caller_script), &name) {
        Ok((instance, planned)) => (
            InFlightCall::of(instance, planned),
            planned.api_call.access == crate::model::Access::Write,
        ),
        Err(err) => return BridgeReply::Refused(error_object::of_dispatch_error(&err)),
    };
    if writes
        && let Some(link) = host.link
        && link.mark_write().await.is_err()
    {
        // Fail closed (R3/T7): an unmarked write could be repeated by a delivery retry.
        return BridgeReply::Refused(error_object::refusal(
            "write_not_recorded",
            crate::runtime::body::WRITE_NOT_MARKED,
        ));
    }
    let marked = host
        .link
        .map(|l| l.in_flight.begin(vec![marker; call.batch.len()]));

    let items: Vec<(CallName, Value)> = call
        .batch
        .iter()
        .cloned()
        .map(|args| (name.clone(), args))
        .collect();
    let outcome = run_batch(
        plan,
        host.ctx,
        host.limits,
        meter,
        Some(caller_script),
        items,
    )
    .await;

    // Every upstream call a script makes still has to reach the audit trail, or a script tool
    // would record a run with zero `run_calls` rows and the auditability claim would be false
    // for exactly the tools that do the most. Entries are re-indexed onto one monotonic sequence
    // across the whole script run, because each batch numbers its own items from zero and
    // `run_calls` is keyed `UNIQUE(run_id, seq)`.
    if let Ok(mut sink) = audit.lock() {
        let base = sink.len();
        let indexed: Vec<BatchEntry> = outcome
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| BatchEntry {
                index: base + i,
                name: e.name.clone(),
                outcome: e.outcome.clone(),
            })
            .collect();
        if let Some(link) = host.link {
            link.publish_calls(&indexed);
        }
        sink.extend(indexed);
    }
    if let (Some(link), Some(key)) = (host.link, marked) {
        link.in_flight.end(key);
    }

    // Every item failing on the run's own wall clock (as opposed to one slow call's own
    // per-request timeout, which stays a per-item `Failed` entry) means the deadline was already
    // gone before this batch could even start — see `runtime::partial::run_batch`'s own
    // `remaining_time()` check. That is promoted to termination rather than left as an ordinary
    // catchable per-item failure a `try`/`catch` loop could spin on indefinitely.
    if outcome.status == BatchStatus::AllFailedOnBudget(BudgetAxis::WallClock) {
        return BridgeReply::Terminated("budget exceeded: wall_clock".to_owned());
    }

    BridgeReply::Entries(outcome.entries.iter().map(entry_to_json).collect())
}

/// The script-visible shape of one batch entry: `ok` + `index` always; `value` iff `ok`, `error`
/// iff not.
///
/// `error` is an **object**, not a string: it carries the `kind` tag from
/// [`crate::runtime::dispatch::DispatchError`] so a script can branch on the failure
/// (`if !r.ok && r.error.kind == "http_status"`) instead of pattern-matching prose. Flattening it
/// to a message would make the per-item error shape useless for anything but logging, which
/// defeats the point of returning per-item errors at all. [`ItemOutcome::error_object`]
/// (`runtime::partial`) is what actually builds it — the same call
/// `runtime::recorder::errors_json` makes for a run's persisted `errors[]`, so a script's view of
/// a failure and the audit record of it cannot disagree; this function no longer has a
/// serialization of its own to drift.
fn entry_to_json(entry: &BatchEntry) -> Value {
    match &entry.outcome {
        ItemOutcome::Ok(outcome) => json!({
            "ok": true,
            "index": entry.index,
            "value": outcome.value,
        }),
        _ => json!({
            "ok": false,
            "index": entry.index,
            // `entry_to_json` only ever reaches a non-`Ok` arm here, so `error_object()` is
            // never `None` — but a stray `internal` tag is a far safer failure mode than a
            // panic if that invariant is ever violated.
            "error": entry
                .outcome
                .error_object()
                .unwrap_or_else(|| error_object::refusal("internal", "api call failed")),
        }),
    }
}
