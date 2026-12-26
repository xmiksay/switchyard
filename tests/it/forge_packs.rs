//! Fáze 10: the example forge packs (`examples/forge/`) import over the installed plugins and
//! approve (their agents plan: the plugin's endpoint, its git instance for the checkout, I5), and
//! their handlers run on the plugin's hook — mapping events that do not start the agent to
//! `ignored`, a closed issue to `forgotten`.

use crate::forge_support::{self, BOT, GITHUB_PACK, GITLAB_PACK};
use crate::nested_support;
use crate::trigger_support::{TWorld, sign};

use std::collections::BTreeMap;

use anyhow::Result;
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
    w.0.db.teardown().await
}
