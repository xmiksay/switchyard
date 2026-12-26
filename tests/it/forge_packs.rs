//! Fáze 10: the example forge packs (`examples/forge/`) import over the installed plugins and
//! approve (their agents plan: the plugin's endpoint, its git instance for the checkout, I5), and
//! their handlers run on the plugin's hook — mapping events that do not start the agent to
//! `ignored`, a closed issue to `forgotten` — and a pull or merge request's mention to a session
//! checked out at the forge's head ref (it exists in the base repository, also for a fork).

use crate::forge_support::{self, BOT, GITHUB_PACK, GITLAB_PACK};
use crate::nested_support;
use crate::trigger_support::{TWorld, sign};

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use axum::http::StatusCode;
use serde_json::{Value, json};

use switchyard::model::Scope;
use switchyard::pack::Pack;

async fn github_event(w: &TWorld, id: &str, kind: &str, body: Value) -> Result<Value> {
    let bytes = serde_json::to_vec(&body)?;
    let sig = sign(&bytes);
    let headers = [
        ("x-hub-signature-256", sig.as_str()),
        ("x-github-delivery", id),
        ("x-github-event", kind),
    ];
    let (status, resp, _) = w
        .deliver("github-events", &headers, Some("application/json"), bytes)
        .await;
    anyhow::ensure!(status == StatusCode::ACCEPTED, "{status} {resp:?}");
    forge_support::handled(w, "github-events", id).await
}

/// The `vars` of the agent run a handler `started`.
async fn started_vars(w: &TWorld, v: &Value) -> Result<Value> {
    anyhow::ensure!(v["action"] == "started", "{v:?}");
    let id = v["session_id"].as_str().context("a session id")?.parse()?;
    Ok(w.run(id).await.input_redacted["vars"].clone())
}

#[tokio::test]
async fn the_github_example_imports_and_its_handler_maps_events() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    forge_support::install(&w, "github", BTreeMap::new()).await?;
    let p: Pack = serde_norway::from_str(GITHUB_PACK)?;
    forge_support::import(&w, &p).await?;
    let agent = w
        .stores
        .agent()
        .get(Scope::Space, &"forge-github-coder".parse()?)
        .await?;
    assert!(agent.is_some());
    let w = TWorld(w);
    forge_support::enable_hook(&w, "github-events", "forge-github-handler").await?;

    let repo = json!({"full_name": "acme/app", "name": "app", "owner": {"login": "acme"}});
    let opened = json!({"action": "opened", "repository": repo, "sender": {"login": "alice"},
                        "issue": {"number": 1, "title": "Plain", "assignees": [], "labels": []}});
    let v = github_event(&w, "g-1", "issues", opened).await?;
    assert_eq!(v, json!({"action": "ignored", "session_id": null}));
    // Its own bot's events never start anything, whatever they say.
    let own = json!({"action": "created", "repository": repo, "sender": {"login": BOT},
                     "issue": {"number": 1}, "comment": {"id": 1, "body": format!("@{BOT} hi")}});
    let v = github_event(&w, "g-2", "issue_comment", own).await?;
    assert_eq!(v["action"], "ignored");
    let closed = json!({"action": "closed", "repository": repo, "sender": {"login": "alice"},
                        "issue": {"number": 1}});
    let v = github_event(&w, "g-3", "issues", closed).await?;
    assert_eq!(v["action"], "forgotten");

    // A comment mentioning the bot in a pull request's conversation (`issue_comment`, no branch):
    // the session checks out the pull request's head ref.
    let mention = |action: &str, body: String| {
        json!({"action": action, "repository": repo, "sender": {"login": "alice"},
               "issue": {"number": 7, "title": "PR", "pull_request": {"url": "x"}},
               "comment": {"id": 2, "body": body}})
    };
    let v = github_event(
        &w,
        "g-4",
        "issue_comment",
        mention("edited", format!("@{BOT} hi")),
    )
    .await?;
    assert_eq!(
        v["action"], "ignored",
        "an edited comment is not a new mention"
    );
    let v = github_event(
        &w,
        "g-5",
        "issue_comment",
        mention("created", format!("@{BOT}2 hi")),
    )
    .await?;
    assert_eq!(v["action"], "ignored", "another account's handle");
    let v = github_event(
        &w,
        "g-6",
        "issue_comment",
        mention("created", format!("hi @{BOT}.")),
    )
    .await?;
    let vars = started_vars(&w, &v).await?;
    assert_eq!(vars["ref"], "refs/pull/7/head");
    assert_eq!(vars["kind"], "pull request");
    assert_eq!(vars["number"], 7);
    w.0.db.teardown().await
}

#[tokio::test]
async fn the_gitlab_example_imports_and_its_handler_maps_events() -> Result<()> {
    let w = nested_support::world(&[]).await?;
    forge_support::install(&w, "gitlab", BTreeMap::new()).await?;
    let p: Pack = serde_norway::from_str(GITLAB_PACK)?;
    forge_support::import(&w, &p).await?;
    let w = TWorld(w);
    forge_support::enable_hook(&w, "gitlab-events", "forge-gitlab-handler").await?;

    let project = json!({"path_with_namespace": "grp/app", "default_branch": "main"});
    let update = json!({"object_kind": "issue", "user": {"username": "alice"}, "project": project,
                        "object_attributes": {"iid": 3, "action": "update", "title": "Plain"}});
    let v = forge_support::gitlab_event(&w, "l-1", "Issue Hook", update).await?;
    assert_eq!(v, json!({"action": "ignored", "session_id": null}));
    let closed = json!({"object_kind": "issue", "user": {"username": "alice"}, "project": project,
                        "object_attributes": {"iid": 3, "action": "close"}});
    let v = forge_support::gitlab_event(&w, "l-2", "Issue Hook", closed).await?;
    assert_eq!(v["action"], "forgotten");

    // A note mentioning the bot on a merge request: its head ref, not the (fork's) source branch.
    let note_as = |action: &str, text: String| {
        json!({"object_kind": "note", "user": {"username": "alice"}, "project": project,
               "object_attributes": {"id": 9, "note": text, "noteable_type": "MergeRequest",
                                     "action": action},
               "merge_request": {"iid": 5, "title": "MR", "source_branch": "feature"}})
    };
    let note = |text: String| note_as("create", text);
    let v =
        forge_support::gitlab_event(&w, "l-3", "Note Hook", note(format!("@{BOT}-old hi"))).await?;
    assert_eq!(v["action"], "ignored", "another account's handle");
    let edited = note_as("update", format!("@{BOT} hi"));
    let v = forge_support::gitlab_event(&w, "l-5", "Note Hook", edited).await?;
    assert_eq!(
        v["action"], "ignored",
        "an edited note is not a new mention"
    );
    let v = forge_support::gitlab_event(&w, "l-4", "Note Hook", note(format!("@{BOT} hi"))).await?;
    let vars = started_vars(&w, &v).await?;
    assert_eq!(vars["ref"], "refs/merge-requests/5/head");
    assert_eq!(vars["kind"], "merge request");
    w.0.db.teardown().await
}
