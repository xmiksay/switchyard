//! Skills and agents on the MCP control plane (roadmap Fáze 12): a personal round trip, a
//! preview that masks the run token and every scope variable, a oneshot test with its cost (and
//! a pending one its tester reads), a
//! session agent's test that starts the session (whose process gets its scope variables), a
//! missing variable refusing the run, and a run token that never reaches the control plane —
//! nor does any tool answer carry one.

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use sea_orm::{ConnectionTrait, Statement};
use serde_json::{Value, json};

use switchyard::model::Scope;
use switchyard::secret::Secret;

use crate::agent_support::{self, session};
use crate::cp_world::{call, token};

fn sha256_hex(s: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

const CHAT_SECRET: &str = "chat-secret-value-never-shown";

fn agent(extra: Value) -> Value {
    let mut a = serde_json::to_value(agent_support::reviewer()).unwrap_or_default();
    a["endpoints"] = json!([]);
    a["skills"] = json!([]);
    a["allowed_tools"] = json!(["Read"]);
    if let (Some(a), Some(extra)) = (a.as_object_mut(), extra.as_object()) {
        a.extend(extra.clone());
    }
    a
}

#[tokio::test]
async fn skills_and_agents_round_trip_and_preview_masks_secrets() -> Result<()> {
    let w = agent_support::world().await?;
    let (me, tok) = token(&w, &["member"]).await?;
    let mut seen = String::new();
    let skill = json!({"slug": "my-skill", "description": "Mine", "body": "Do it.",
                       "files": {"notes.md": "n"}});
    let (err, created) = call(&w, &tok, "skill.create", skill).await;
    assert!(!err, "{created:?}");
    let (err, _) = call(&w, &tok, "skill.get", json!({"slug": "my-skill"})).await;
    assert!(!err);

    let mut body = agent(json!({"skills": ["my-skill"], "vars": ["MY_KEY"]}));
    body["slug"] = json!("my-agent");
    let (err, created) = call(&w, &tok, "agent.create", body.clone()).await;
    assert!(!err, "{created:?}");
    assert_eq!(created["vars"], json!(["MY_KEY"]));
    assert!(
        w.stores
            .agent()
            .get(Scope::User(me), &"my-agent".parse()?)
            .await?
            .is_some()
    );
    body["description"] = json!("Changed");
    let (err, _) = call(&w, &tok, "agent.update", body).await;
    assert!(!err);
    let (_, got) = call(&w, &tok, "agent.get", json!({"slug": "my-agent"})).await;
    assert_eq!(got["description"], json!("Changed"));

    let (err, preview) = call(
        &w,
        &tok,
        "agent.preview",
        json!({"slug": "my-agent", "vars": {"scenario": "success"}}),
    )
    .await;
    assert!(!err && preview["ok"] == json!(true), "{preview:?}");
    assert_eq!(preview["env"]["SY_RUN_TOKEN"], json!("***"));
    assert_eq!(preview["env"]["MY_KEY"], json!("***"));
    assert!(
        preview["files"].to_string().contains("my-skill"),
        "{preview:?}"
    );
    // The tool rules are flags (#49): the preview shows them, no workspace settings.json.
    assert!(
        preview["files"].get(".claude/settings.json").is_none(),
        "{preview:?}"
    );
    assert_eq!(preview["permission_mode"], json!("default"), "{preview:?}");
    assert_eq!(
        preview["disallowed_tools"],
        json!(["AskUserQuestion"]),
        "{preview:?}"
    );
    seen.push_str(&preview.to_string());

    let (_, list) = call(&w, &tok, "agent.list", json!({})).await;
    seen.push_str(&list.to_string());
    let (err, deleted) = call(&w, &tok, "agent.delete", json!({"slug": "my-agent"})).await;
    assert!(
        !err && deleted == json!({"deleted": true, "pending": false}),
        "{deleted:?}"
    );
    let (err, _) = call(&w, &tok, "skill.delete", json!({"slug": "my-skill"})).await;
    assert!(!err);
    assert!(!seen.contains("sy_run_"), "a run token in a tool answer");
    w.db.teardown().await
}

#[tokio::test]
async fn a_oneshot_test_answers_its_value_and_cost() -> Result<()> {
    let w = agent_support::world().await?;
    let (_, approver) = token(&w, &["member", "approver"]).await?;
    let args = json!({"slug": "reviewer", "vars": {"scenario": "success"}, "prompt": "PR #7"});
    let (err, ran) = call(&w, &approver, "agent.test", args.clone()).await;
    assert!(!err, "{ran:?}");
    assert_eq!(ran["status"], json!("succeeded"), "{ran:?}");
    assert_eq!(ran["cost_usd"], json!(0.0123));
    assert!(!ran.to_string().contains("sy_run_"));
    let (_, member) = token(&w, &["member"]).await?;
    let (err, refused) = call(&w, &member, "agent.test", args).await;
    assert!(err, "{refused:?}");

    // A variable the agent names but its scope does not hold refuses the run before it starts.
    let (_, admin) = token(&w, &["member", "admin"]).await?;
    let mut body = agent(json!({"vars": ["NOT_SET"]}));
    body["slug"] = json!("needs-var");
    body["scope"] = json!("space");
    let (err, created) = call(&w, &admin, "agent.create", body).await;
    assert!(!err, "{created:?}");
    let (err, ran) = call(
        &w,
        &admin,
        "agent.test",
        json!({"slug": "needs-var", "vars": {"scenario": "success"}}),
    )
    .await;
    assert!(!err, "{ran:?}");
    assert_eq!(ran["draft"], json!(true));
    assert!(ran["error"].to_string().contains("missing_var"), "{ran:?}");
    w.db.teardown().await
}

/// A oneshot test past `wait_s` answers `pending`; its tester — an approver without
/// `agent.<slug>.read` — then reads the run with `run.get`, another approver does not.
#[tokio::test]
async fn a_pending_oneshot_test_is_read_by_its_tester() -> Result<()> {
    let w = agent_support::world().await?;
    let (_, approver) = token(&w, &["member", "approver"]).await?;
    let args = json!({"slug": "reviewer", "vars": {"scenario": "timeout"}, "wait_s": 1});
    let (err, ran) = call(&w, &approver, "agent.test", args).await;
    assert!(!err, "{ran:?}");
    assert_eq!(ran["pending"], json!(true), "{ran:?}");
    let id = ran["run_id"].as_str().context("run_id")?.to_owned();
    let (_, someone) = token(&w, &["member", "approver"]).await?;
    let (err, hidden) = call(&w, &someone, "run.get", json!({"id": id})).await;
    assert!(err, "another approver reads it: {hidden:?}");
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let (err, run) = call(&w, &approver, "run.get", json!({"id": id})).await;
        assert!(!err, "the tester cannot read the pending test: {run:?}");
        let text = run.to_string();
        if !["\"queued\"", "\"dispatched\"", "\"running\""]
            .iter()
            .any(|s| text.contains(&format!("\"status\":{s}")))
        {
            assert!(text.contains("timed_out"), "{run:?}");
            break;
        }
        assert!(std::time::Instant::now() < until, "never ended: {run:?}");
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    w.db.teardown().await
}

#[tokio::test]
async fn a_session_test_starts_the_session_with_its_variables() -> Result<()> {
    let w = agent_support::world().await?;
    w.stores
        .var()
        .set(
            Scope::Space,
            "CHAT_SECRET",
            &Secret::for_tests(CHAT_SECRET),
            Some(w.admin_id),
        )
        .await?;
    let (_, admin) = token(&w, &["member", "admin"]).await?;
    let mut body = serde_json::to_value(session::chatty())?;
    body["slug"] = json!("chatty-vars");
    body["scope"] = json!("space");
    body["vars"] = json!(["CHAT_SECRET"]);
    let (err, created) = call(&w, &admin, "agent.create", body).await;
    assert!(!err, "{created:?}");
    let (err, started) = call(
        &w,
        &admin,
        "agent.test",
        json!({"slug": "chatty-vars", "vars": {"scenario": "hello"}}),
    )
    .await;
    assert!(!err, "{started:?}");
    let id = started["session_id"].as_str().context("session_id")?;
    assert_eq!(started["run_id"], json!(id));
    // The fake CLI dumps its environment into the workspace on every message.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let env = loop {
        let dumped = session::workspace(id)
            .and_then(|ws| std::fs::read_to_string(ws.join("ws/env-dump.txt")).ok());
        match dumped {
            Some(env) if env.contains("CHAT_SECRET=") => break env,
            _ if std::time::Instant::now() > until => anyhow::bail!("no env dump"),
            _ => tokio::time::sleep(std::time::Duration::from_millis(100)).await,
        }
    };
    assert!(
        env.contains(&format!("CHAT_SECRET={CHAT_SECRET}")),
        "the process got its variable"
    );
    let output = agent_support::stream_lines(&w, id, "chat")
        .await?
        .join("\n");
    assert!(!output.contains(CHAT_SECRET), "masked in the output");
    assert!(
        !crate::command_support::all_run_text(&w)
            .await?
            .contains(CHAT_SECRET)
    );
    w.db.teardown().await
}

#[tokio::test]
async fn a_run_token_never_reaches_the_control_plane() -> Result<()> {
    let w = agent_support::world().await?;
    let (_, body) = agent_support::test_run(
        &w,
        &w.admin_cookie.clone(),
        "reviewer",
        json!({"vars": {"scenario": "success"}}),
    )
    .await;
    let run_id: uuid::Uuid = body["run_id"].as_str().unwrap_or_default().parse()?;
    let run_token = switchyard::runtime::agent::mint_run_token();
    w.stores
        .run()
        .set_run_token(run_id, &sha256_hex(&run_token))
        .await?;
    w.db.conn
        .execute(Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "UPDATE runs SET status = 'running', finished_at = NULL, outcome = NULL WHERE id = $1",
            [run_id.into()],
        ))
        .await?;
    // Live, it works on its endpoint …
    let (status, _) = w
        .json(
            Method::POST,
            "/mcp/cmds",
            Some(&run_token),
            None,
            Some(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    // … but bare `/mcp` refuses it: no tool list, no definition.
    for (method, params) in [
        ("tools/list", json!({})),
        (
            "tools/call",
            json!({"name": "agent.create", "arguments": {"slug": "x"}}),
        ),
    ] {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let (status, refused) = w
            .json(Method::POST, "/mcp", Some(&run_token), None, Some(body))
            .await;
        assert!(
            status != StatusCode::OK || refused.get("error").is_some(),
            "{method}: {status} {refused:?}"
        );
        assert!(refused.get("result").is_none(), "{refused:?}");
    }
    assert!(
        w.stores
            .agent()
            .get(Scope::Space, &"x".parse()?)
            .await?
            .is_none()
    );
    w.db.teardown().await
}
