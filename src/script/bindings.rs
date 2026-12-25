//! The script host API (design §5): `api` / `api_many` / `api_try`, `endpoint` (a whole endpoint's
//! tool as a child run, roadmap 2d), `event` (the trigger's delivery or firing, Fáze 3 — the one
//! synchronous binding, reaching nothing outside the VM) and `state_get` / `state_set` / `state_delete` /
//! `state_compare` / `state_cas`. These are the only script-callable
//! functions that reach anything outside the VM, and even they do not do so directly: each
//! marshals its arguments to JSON, sends a [`HostCall`] across the bridge and awaits the reply.
//! I1 is enforced on the other side ([`super::bridge`], via `runtime::dispatch::resolve`).
//!
//! All eight are `async` — a script writes `api("instance", "method", #{..}).await?`. Every one returns a Rune
//! `Result`: `Ok(..)` with the documented value, or `Err(error)` where `error` is the tagged
//! `#{kind, message, ..}` object a script can branch on. `api` additionally returns `Err` for a
//! failed upstream call; `api_try`/`api_many` report per-item failures inside their `Ok` value.
//! A wall-clock termination is not an `Err`: it stops the VM, and is recorded in
//! [`Host::terminated`] so the run reports `Terminated`.
//!
//! This surface is a contract (`docs/architecture.md`, replaceable layers) — the golden probe in
//! `engine`'s tests pins it.

use std::future::Future;
use std::sync::{Arc, Mutex};

use rune::runtime::{Object, TypeHash, VmResult};
use rune::{ContextError, Module, Value};
use serde_json::Value as Json;
use tokio::sync::{mpsc, oneshot};

use super::bridge::{BindingCall, BridgeReply, EndpointCall, HostCall};
use super::dates::Span;
use super::marshal;
use super::state::{StateCall, StateOp, WriteOpts};
use crate::model::StateMode;
use crate::runtime::error_object::refusal;

/// The script-facing names this module registers.
pub const BINDING_NAMES: &[&str] = &[
    "api",
    "api_many",
    "api_try",
    "endpoint",
    "event",
    "state_cas",
    "state_compare",
    "state_delete",
    "state_get",
    "state_set",
];

/// The VM thread's handle on the bridge.
#[derive(Clone)]
pub struct Host {
    pub tx: mpsc::UnboundedSender<HostCall>,
    /// Set when the bridge answered `Terminated` — the reason the VM was stopped.
    pub terminated: Arc<Mutex<Option<String>>>,
    /// The trigger's event (Fáze 3) — `event()`; `None` outside a hook or schedule run.
    pub event: Option<Arc<Json>>,
}

type Reply = VmResult<Result<Value, Value>>;

impl Host {
    async fn round_trip(
        &self,
        make: impl FnOnce(oneshot::Sender<BridgeReply>) -> HostCall,
    ) -> VmResult<BridgeReply> {
        let (reply, wait) = oneshot::channel();
        if self.tx.send(make(reply)).is_err() {
            return VmResult::panic("script host bridge closed");
        }
        match wait.await {
            Ok(BridgeReply::Terminated(reason)) => {
                if let Ok(mut cell) = self.terminated.lock() {
                    *cell = Some(reason.clone());
                }
                VmResult::panic(reason)
            }
            Ok(reply) => VmResult::Ok(reply),
            Err(_) => VmResult::panic("script host bridge dropped"),
        }
    }

    async fn api(
        &self,
        instance: String,
        method: String,
        batch: Vec<Json>,
    ) -> VmResult<Result<Vec<Json>, Json>> {
        let reply = rune::vm_try!(
            self.round_trip(|reply| HostCall::Api(BindingCall {
                instance,
                method,
                batch,
                reply
            }))
            .await
        );
        match reply {
            BridgeReply::Entries(entries) if !entries.is_empty() => VmResult::Ok(Ok(entries)),
            BridgeReply::Refused(error) => VmResult::Ok(Err(error)),
            _ => VmResult::panic("unexpected reply from the script host bridge"),
        }
    }

    async fn state(&self, op: StateOp) -> Reply {
        let reply = rune::vm_try!(
            self.round_trip(|reply| HostCall::State(StateCall { op, reply }))
                .await
        );
        match reply {
            BridgeReply::Value(v) => ok(&v),
            BridgeReply::Refused(e) => err(&e),
            _ => VmResult::panic("unexpected reply from the script host bridge"),
        }
    }
}

fn to_rune(json: &Json) -> VmResult<Value> {
    match marshal::to_value(json) {
        Ok(v) => VmResult::Ok(v),
        Err(e) => VmResult::panic(e.to_string()),
    }
}

fn ok(json: &Json) -> Reply {
    VmResult::Ok(Ok(rune::vm_try!(to_rune(json))))
}

fn err(json: &Json) -> Reply {
    VmResult::Ok(Err(rune::vm_try!(to_rune(json))))
}

fn to_json(what: &str, value: &Value) -> Result<Json, Json> {
    marshal::to_json(value).map_err(|e| refusal("invalid_argument", &format!("{what}: {e}")))
}

/// `#{ttl?, mode?}` — `()` means all defaults. `ttl` is whole seconds or a `Span`.
fn write_opts(opts: &Value) -> Result<WriteOpts, Json> {
    let mut out = WriteOpts {
        ttl_ms: None,
        mode: StateMode::Value,
    };
    if marshal::to_json(opts).is_ok_and(|j| j.is_null()) {
        return Ok(out);
    }
    let bad = |m: &str| refusal("invalid_argument", m);
    let obj = opts
        .borrow_ref::<Object>()
        .map_err(|_| bad("options must be an object like #{ttl: 60, mode: \"hash\"}"))?;
    for (k, v) in obj.iter() {
        match k.as_str() {
            "ttl" if v.type_hash() == Span::HASH => {
                let span = v
                    .borrow_ref::<Span>()
                    .map_err(|_| bad("ttl: unreadable span"))?;
                out.ttl_ms = Some(span.inner().num_milliseconds());
            }
            "ttl" => {
                let secs = rune::from_value::<i64>(v.clone())
                    .map_err(|_| bad("ttl must be whole seconds or a Span"))?;
                out.ttl_ms = Some(secs.saturating_mul(1000));
            }
            "mode" => {
                let mode = marshal::to_json(v)
                    .ok()
                    .and_then(|m| m.as_str().and_then(StateMode::parse))
                    .ok_or_else(|| bad("mode must be \"value\" or \"hash\""))?;
                out.mode = mode;
            }
            other => return Err(bad(&format!("unknown option {other:?}"))),
        }
    }
    Ok(out)
}

/// Runs `f` unless preparing its arguments already failed, in which case the failure is the
/// script's `Err(..)` without crossing the bridge.
async fn or_refused<F: Future<Output = Reply>>(prepared: Result<F, Json>) -> Reply {
    match prepared {
        Ok(f) => f.await,
        Err(e) => err(&e),
    }
}

pub fn register(module: &mut Module, host: Host) -> Result<(), ContextError> {
    // Synchronous: the event is fixed for the run, no bridge round trip.
    let event = host.event.clone();
    module
        .function("event", move || -> VmResult<Value> {
            to_rune(event.as_deref().unwrap_or(&Json::Null))
        })
        .build()?;

    let h = host.clone();
    module
        .function(
            "api",
            move |instance: String, method: String, args: Value| {
                let h = h.clone();
                let args = to_json("api", &args);
                async move {
                    let args = match args {
                        Ok(a) => a,
                        Err(e) => return err(&e),
                    };
                    match rune::vm_try!(h.api(instance, method, vec![args]).await) {
                        Ok(mut entries) => {
                            let entry = entries.remove(0);
                            if entry.get("ok").and_then(Json::as_bool) == Some(true) {
                                ok(entry.get("value").unwrap_or(&Json::Null))
                            } else {
                                let fallback = refusal("internal", "api call failed");
                                err(entry.get("error").unwrap_or(&fallback))
                            }
                        }
                        Err(e) => err(&e),
                    }
                }
            },
        )
        .build()?;

    let h = host.clone();
    module
        .function(
            "api_try",
            move |instance: String, method: String, args: Value| {
                let h = h.clone();
                let args = to_json("api_try", &args);
                async move {
                    let args = match args {
                        Ok(a) => a,
                        Err(e) => return err(&e),
                    };
                    match rune::vm_try!(h.api(instance, method, vec![args]).await) {
                        Ok(mut entries) => ok(&entries.remove(0)),
                        Err(e) => err(&e),
                    }
                }
            },
        )
        .build()?;

    let h = host.clone();
    module
        .function(
            "api_many",
            move |instance: String, method: String, list: Value| {
                let h = h.clone();
                let batch = to_json("api_many", &list).and_then(|j| match j {
                    Json::Array(items) => Ok(items),
                    _ => Err(refusal(
                        "invalid_argument",
                        "api_many expects an array of argument objects",
                    )),
                });
                async move {
                    let batch = match batch {
                        Ok(b) => b,
                        Err(e) => return err(&e),
                    };
                    match rune::vm_try!(h.api(instance, method, batch).await) {
                        Ok(entries) => ok(&Json::Array(entries)),
                        Err(e) => err(&e),
                    }
                }
            },
        )
        .build()?;

    let h = host.clone();
    module
        .function(
            "endpoint",
            move |name: String, tool: String, args: Value| {
                let h = h.clone();
                let args = to_json("endpoint", &args);
                async move {
                    let args = match args {
                        Ok(Json::Null) => Json::Object(Default::default()),
                        Ok(a) => a,
                        Err(e) => return err(&e),
                    };
                    let reply = rune::vm_try!(
                        h.round_trip(|reply| HostCall::Endpoint(EndpointCall {
                            endpoint: name,
                            tool,
                            args,
                            reply,
                        }))
                        .await
                    );
                    match reply {
                        BridgeReply::Value(v) => ok(&v),
                        BridgeReply::Refused(e) => err(&e),
                        _ => VmResult::panic("unexpected reply from the script host bridge"),
                    }
                }
            },
        )
        .build()?;

    let h = host.clone();
    module
        .function("state_get", move |ns: String, key: String| {
            let h = h.clone();
            async move { h.state(StateOp::Get { ns, key }).await }
        })
        .build()?;

    let h = host.clone();
    module
        .function("state_delete", move |ns: String, key: String| {
            let h = h.clone();
            async move { h.state(StateOp::Delete { ns, key }).await }
        })
        .build()?;

    let h = host.clone();
    module
        .function(
            "state_compare",
            move |ns: String, key: String, candidate: String| {
                let h = h.clone();
                async move { h.state(StateOp::Compare { ns, key, candidate }).await }
            },
        )
        .build()?;

    let h = host.clone();
    module
        .function(
            "state_set",
            move |ns: String, key: String, value: Value, opts: Value| {
                let h = h.clone();
                let prepared = to_json("state_set", &value).and_then(|value| {
                    let opts = write_opts(&opts)?;
                    let h = h.clone();
                    Ok(async move {
                        h.state(StateOp::Set {
                            ns,
                            key,
                            value,
                            opts,
                        })
                        .await
                    })
                });
                or_refused(prepared)
            },
        )
        .build()?;

    module
        .function(
            "state_cas",
            move |ns: String, key: String, expected: i64, value: Value, opts: Value| {
                let prepared = to_json("state_cas", &value).and_then(|value| {
                    let opts = write_opts(&opts)?;
                    let h = host.clone();
                    let op = StateOp::Cas {
                        ns,
                        key,
                        expected,
                        value,
                        opts,
                    };
                    Ok(async move { h.state(op).await })
                });
                or_refused(prepared)
            },
        )
        .build()?;
    Ok(())
}
