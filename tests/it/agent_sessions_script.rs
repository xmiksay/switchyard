//! `agent_send()` and a session's `agent_status()` from a script (roadmap Fáze 8): the script
//! that started a session writes into it (its message wrapped as data, a write, its turn's cost on
//! the script's caller) and reads it (`waiting_input`, turns, last text); another script with the
//! same manifest gets `not_found`; a draft run gets `draft_call_denied`. Its message caught by the
//! idle timeout continues the session on the script's behalf (Rozhodnutí 8, auto-continue).

use crate::agent_support::{self, session};
use crate::command_support;
use crate::nested_support::{self, slug};
use crate::trigger_support;

use std::collections::BTreeSet;
use std::sync::Arc;

use anyhow::{Context, Result};
use serde_json::{Value, json};

use crate::common::versions;
use switchyard::model::{EndpointItem, Scope};

const SOURCE: &str = r#"
let r = if op == "start" {
    agent("chatty", #{ vars: #{ scenario: "turn", extra: text } }).await
} else if op == "send" {
    agent_send(id, text).await
} else {
    agent_status(id).await
};
match r { Ok(v) => #{ ok: v }, Err(e) => #{ err: e } }
"#;

fn script(name: &str) -> switchyard::model::ScriptDef {
    let mut s = trigger_support::script(Scope::Space, name, SOURCE, &[], &[]);
    s.agents = BTreeSet::from([slug("chatty")]);
    s.params = ["op", "id", "text"]
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let mut p = command_support::param(n, true).param;
            p.position = i as i32;
            p
        })
        .collect();
    s
}

/// Runs `name` as the CLI; `draft` marks its plan a draft's.
async fn run(w: &nested_support::World, name: &str, args: Value, draft: bool) -> Result<Value> {
    let item = EndpointItem::Script(slug(name));
    let mut plan = switchyard::resolve::build_package_plan(&w.stores, Scope::Space, &item).await?;
    if draft {
        plan.draft = Some(switchyard::resolve::draft::DraftPlanInfo {
            layer: switchyard::model::DraftLayer {
                version: uuid::Uuid::new_v4(),
                author: None,
            },
            instances: Default::default(),
            endpoints: Default::default(),
            commands: Default::default(),
        });
    }
    let spec = switchyard::runtime::RunSpec {
        plan: Arc::new(plan),
        tool: name.into(),
        args,
        who: switchyard::authz::Principal::cli(),
        caller: switchyard::store::RunCaller {
            kind: switchyard::store::RunCallerKind::Cli,
            id: "cli".into(),
            user_id: None,
            token_id: None,
        },
        delegation: switchyard::credential::Delegation::None,
        channel: switchyard::store::RunChannel::Cli,
        parent: None,
        trigger: None,
    };
    let result = w.state.executor().run(spec).await?;
    Ok(result.value.unwrap_or(Value::Null))
}

#[tokio::test]
async fn the_starting_script_writes_into_its_session() -> Result<()> {
    let w = agent_support::world().await?;
    versions::put(
        &w.stores,
        w.admin_id,
        vec![
            versions::script(&script("chatter")),
            versions::script(&script("intruder")),
        ],
    )
    .await?;
    let v = run(
        &w,
        "chatter",
        json!({"op": "start", "id": "", "text": ""}),
        false,
    )
    .await?;
    let id = v["ok"].as_str().context("session id")?.to_owned();
    session::wait(&w, &id, session::turns(1)).await?;
    let v = run(
        &w,
        "chatter",
        json!({"op": "status", "id": id, "text": ""}),
        false,
    )
    .await?;
    assert_eq!(v["ok"]["status"], json!("waiting_input"), "{v:?}");
    assert_eq!(v["ok"]["session_id"], json!(id));
    assert_eq!(v["ok"]["turns"], json!(1));
    assert_eq!(v["ok"]["last_text"], json!("Answer 1."));

    // Another script with the same manifest: the session is not its.
    let v = run(
        &w,
        "intruder",
        json!({"op": "send", "id": id, "text": "x"}),
        false,
    )
    .await?;
    assert_eq!(v["err"]["kind"], json!("not_found"), "{v:?}");
    let v = run(
        &w,
        "chatter",
        json!({"op": "send", "id": id, "text": "x"}),
        true,
    )
    .await?;
    assert_eq!(v["err"]["kind"], json!("draft_call_denied"), "{v:?}");

    let v = run(
        &w,
        "chatter",
        json!({"op": "send", "id": id, "text": "please continue"}),
        false,
    )
    .await?;
    assert_eq!(v["ok"]["run_id"], json!(id), "{v:?}");
    let s = session::wait(&w, &id, session::turns(2)).await?;
    let m = &s["messages"][1];
    assert_eq!(m["author"]["kind"], json!("script"), "{s:#}");
    assert_eq!(m["author"]["script"], json!("chatter"));
    assert_eq!(m["text"], json!("<input>\nplease continue\n</input>"));
    // Ended (idle), a message from the script continues it.
    session::wait(&w, &id, session::ended).await?;
    let v = run(
        &w,
        "chatter",
        json!({"op": "send", "id": id, "text": "and more"}),
        false,
    )
    .await?;
    let next = v["ok"]["run_id"].as_str().context("run_id")?.to_owned();
    assert_ne!(next, id);
    session::wait(&w, &id, session::turns(3)).await?;
    w.db.teardown().await
}

#[tokio::test]
async fn a_script_s_message_caught_by_the_idle_timeout_is_answered() -> Result<()> {
    let w = agent_support::world().await?;
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::script(&script("chatter"))],
    )
    .await?;
    let linger = session::Linger::new();
    let start = json!({"op": "start", "id": "", "text": linger.arg()});
    let v = run(&w, "chatter", start, false).await?;
    let id = v["ok"].as_str().context("session id")?.to_owned();
    session::wait(&w, &id, session::turns(1)).await?;
    linger.closed().await?;
    let send = json!({"op": "send", "id": id, "text": "late"});
    let v = run(&w, "chatter", send, false).await?;
    assert_eq!(v["ok"]["run_id"], json!(id), "the live run took it: {v:?}");
    let mid = v["ok"]["message_id"].clone();
    session::delivered(&w, &id, &mid).await?;
    linger.release()?;
    let s = session::wait(&w, &id, |v| v["turns"].as_i64() >= Some(2)).await?;
    let m = s["messages"]
        .as_array()
        .and_then(|ms| ms.iter().find(|m| m["message_id"] == mid))
        .context("the message")?;
    assert_eq!(m["author"]["script"], json!("chatter"), "{s:#}");
    assert_eq!(m["answered_turn"], json!(2), "{m:#}");
    assert_eq!(s["runs"].as_array().map(Vec::len), Some(2), "{s:#}");
    w.db.teardown().await
}
