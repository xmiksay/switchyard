//! The bindings that start another run — `endpoint(name, tool, args)` (roadmap 2d),
//! `command(slug, args)` (Fáze 4), `agent(name, args)` and `agent_status(id)` (Fáze 7) — split
//! from `bindings.rs` to keep it under the line cap. Each marshals its arguments, crosses the
//! bridge and hands back `Ok(value)` or `Err(error object)`.

use rune::{ContextError, Module, Value};
use serde_json::Value as Json;

use super::bindings::{Host, Reply, err, ok, to_json};
use super::bridge::{AgentCall, AgentOp, BridgeReply, CommandCall, EndpointCall, HostCall};

/// `()` for the arguments means none.
fn args_of(what: &str, args: &Value) -> Result<Json, Json> {
    match to_json(what, args)? {
        Json::Null => Ok(Json::Object(Default::default())),
        a => Ok(a),
    }
}

async fn reply_of(
    h: Host,
    call: impl FnOnce(tokio::sync::oneshot::Sender<BridgeReply>) -> HostCall,
) -> Reply {
    match rune::vm_try!(h.round_trip(call).await) {
        BridgeReply::Value(v) => ok(&v),
        BridgeReply::Refused(e) => err(&e),
        _ => rune::runtime::VmResult::panic("unexpected reply from the script host bridge"),
    }
}

pub(super) fn register(module: &mut Module, host: &Host) -> Result<(), ContextError> {
    let h = host.clone();
    module
        .function(
            "endpoint",
            move |name: String, tool: String, args: Value| {
                let h = h.clone();
                let args = args_of("endpoint", &args);
                async move {
                    let args = match args {
                        Ok(a) => a,
                        Err(e) => return err(&e),
                    };
                    reply_of(h, |reply| {
                        HostCall::Endpoint(EndpointCall {
                            endpoint: name,
                            tool,
                            args,
                            reply,
                        })
                    })
                    .await
                }
            },
        )
        .build()?;

    let h = host.clone();
    module
        .function("command", move |command: String, args: Value| {
            let h = h.clone();
            let args = args_of("command", &args);
            async move {
                let args = match args {
                    Ok(a) => a,
                    Err(e) => return err(&e),
                };
                reply_of(h, |reply| {
                    HostCall::Command(CommandCall {
                        command,
                        args,
                        reply,
                    })
                })
                .await
            }
        })
        .build()?;

    let h = host.clone();
    module
        .function("agent", move |agent: String, args: Value| {
            let h = h.clone();
            let args = args_of("agent", &args);
            async move {
                let args = match args {
                    Ok(a) => a,
                    Err(e) => return err(&e),
                };
                reply_of(h, |reply| {
                    HostCall::Agent(AgentCall {
                        op: AgentOp::Start { agent, args },
                        reply,
                    })
                })
                .await
            }
        })
        .build()?;

    let h = host.clone();
    module
        .function("agent_send", move |session_id: String, text: String| {
            let h = h.clone();
            async move {
                reply_of(h, |reply| {
                    HostCall::Agent(AgentCall {
                        op: AgentOp::Send { session_id, text },
                        reply,
                    })
                })
                .await
            }
        })
        .build()?;

    let h = host.clone();
    module
        .function("agent_status", move |run_id: String| {
            let h = h.clone();
            async move {
                reply_of(h, |reply| {
                    HostCall::Agent(AgentCall {
                        op: AgentOp::Status { run_id },
                        reply,
                    })
                })
                .await
            }
        })
        .build()?;
    Ok(())
}
