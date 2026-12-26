//! Fáze 10 end to end over a fake GitLab (`forge_support::gitlab`): the `gitlab` plugin and the
//! example pack `examples/forge/gitlab-agent.pack.yaml`, a signed hook delivery → the handler →
//! a session of the forge agent with the repository checked out → the agent's note through the
//! plugin's api_call (the fake CLI calls the MCP tool named in its message). A later mention goes
//! into the live session, after its idle end it continues; the bot's own note is ignored, a closed
//! issue forgets the session. The plugin's token reaches the fake GitLab, but never a run, the
//! agent's environment or the checkout's `.git/config`.

use crate::agent_support::{self, session};
use crate::command_support::all_run_text;
use crate::forge_support::{self, BOT, GITLAB_PACK, TOKEN, gitlab};
use crate::nested_support::World;
use crate::trigger_support::TWorld;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

/// The fake CLI's instruction to call `gitlab-create-issue-note` with `body`.
fn reply(body: &str) -> String {
    use base64::Engine;
    let args = json!({"project": "grp/app", "iid": 3, "body": body}).to_string();
    let b64 = base64::engine::general_purpose::STANDARD.encode(args);
    format!("mcpjson:gitlab/gitlab-create-issue-note/{b64}")
}

/// Polls the agent's session until `done` holds.
async fn wait(w: &World, id: &str, done: impl Fn(&Value) -> bool) -> Result<Value> {
    let path = format!("/api/agents/forge-gitlab-coder/sessions/{id}");
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let (status, v) = w
            .json(Method::GET, &path, None, Some(&w.admin_cookie), None)
            .await;
        if status == StatusCode::OK && done(&v) {
            return Ok(v);
        }
        if Instant::now() > until {
            bail!("the session never got there: {status} {v:#}");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn note(project: &Value, user: &str, text: &str) -> Value {
    json!({"object_kind": "note", "user": {"username": user}, "project": project,
           "object_attributes": {"id": 41, "note": text, "noteable_type": "Issue"},
           "issue": {"iid": 3, "title": "Fix it"}})
}

#[tokio::test]
async fn a_hook_drives_a_session_that_answers_on_gitlab() -> Result<()> {
    let w = agent_support::world().await?;
    let gl = gitlab::fake_gitlab().await;
    let params = BTreeMap::from([("base_url".to_owned(), gl.origin.clone())]);
    forge_support::install(&w, "gitlab", params).await?;
    let p = gitlab::example(GITLAB_PACK, Some(&gl.origin))?;
    forge_support::import(&w, &p).await?;
    let w = TWorld(w);
    forge_support::enable_hook(&w, "gitlab-events", "forge-gitlab-handler").await?;
    let project = json!({"path_with_namespace": "grp/app", "default_branch": "main"});

    // 1. Assigned to the bot: a session starts, checks the repository out, answers with a note.
    let assigned = json!({"object_kind": "issue", "user": {"username": "alice"}, "project": project,
        "object_attributes": {"iid": 3, "action": "update", "title": reply("first")},
        "assignees": [{"username": BOT}],
        "changes": {"assignees": {"previous": [], "current": [{"username": BOT}]}}});
    let v = forge_support::gitlab_event(&w, "e-1", "Issue Hook", assigned).await?;
    assert_eq!(v["action"], "started", "{v:?}");
    let id = v["session_id"].as_str().context("session id")?.to_owned();
    let notes = gl.wait_notes(1).await?;
    assert_eq!(notes[0].path, "grp/app/issues/3");
    assert_eq!(notes[0].body, json!({"body": "first"}));
    assert_eq!(notes[0].token.as_deref(), Some(TOKEN));
    let kept = w
        .stores
        .state()
        .get(switchyard::model::Scope::Space, "forge", "grp/app#3")
        .await?;
    assert_eq!(kept.and_then(|e| e.value), Some(json!(id)));
    wait(&w, &id, session::turns(1)).await?;
    let ws = session::workspace(&id).context("the session's workspace")?;
    let readme = std::fs::read_to_string(ws.join("ws/repo/README.md"))?;
    assert_eq!(readme, "hello from git\n");
    let git_config = std::fs::read_to_string(ws.join("ws/repo/.git/config"))?;
    let env = std::fs::read_to_string(ws.join("ws/env-dump.txt"))?;
    assert!(!git_config.contains(TOKEN) && !env.contains(TOKEN));

    // 2. A mention while it is live goes into the same session.
    let mention = note(&project, "alice", &format!("@{BOT} {}", reply("second")));
    let v = forge_support::gitlab_event(&w, "e-2", "Note Hook", mention).await?;
    assert_eq!(v, json!({"action": "sent", "session_id": id}));
    assert_eq!(gl.wait_notes(2).await?[1].body, json!({"body": "second"}));

    // 3. After its idle end, a mention continues it (a new run resuming the CLI's session).
    wait(&w, &id, session::ended).await?;
    let mention = note(&project, "alice", &format!("@{BOT} {}", reply("third")));
    let v = forge_support::gitlab_event(&w, "e-3", "Note Hook", mention).await?;
    assert_eq!(v["action"], "sent", "{v:?}");
    assert_eq!(gl.wait_notes(3).await?[2].body, json!({"body": "third"}));
    wait(&w, &id, session::turns(3)).await?;

    // 4. The bot's own note never reaches the agent (no loop).
    let own = note(&project, BOT, &format!("@{BOT} {}", reply("loop")));
    let v = forge_support::gitlab_event(&w, "e-4", "Note Hook", own).await?;
    assert_eq!(v["action"], "ignored");

    // 5. A closed issue forgets its session.
    let closed = json!({"object_kind": "issue", "user": {"username": "alice"}, "project": project,
                        "object_attributes": {"iid": 3, "action": "close"}});
    let v = forge_support::gitlab_event(&w, "e-5", "Issue Hook", closed).await?;
    assert_eq!(v["action"], "forgotten");
    let gone = w
        .stores
        .state()
        .get(switchyard::model::Scope::Space, "forge", "grp/app#3")
        .await?;
    assert!(gone.is_none());

    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(gl.notes().len(), 3, "the bot's own note started nothing");
    let text = all_run_text(&w).await?;
    assert!(!text.contains(TOKEN), "the plugin's token reached a run");
    w.0.db.teardown().await
}
