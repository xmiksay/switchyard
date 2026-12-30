//! Commands and scope variables on the MCP control plane (roadmap Fáze 12): a personal command's
//! round trip, a space write only as a draft (editor/admin), a preview that masks every scope
//! variable, test runs under `/api`'s rules (approved: approver/admin; a draft: its
//! approver/admin author), a bounded wait answering `pending`, `var.list` without a value, and `env_from` refused.

use std::time::Duration;

use anyhow::{Context, Result};
use serde_json::{Value, json};

use switchyard::model::Scope;

use crate::command_support::{self, TOKEN, echo_tok_value};
use crate::cp_world::{call, token};

fn body(slug: &str, scope: &str) -> Value {
    json!({
        "slug": slug, "scope": scope,
        "description": "Says hi",
        "script": ["printf '\"hi %s\"' \"$who\" > \"$SY_RESULT\""],
        "params": [{"name": "who", "type": "string", "required": true, "pattern": "[a-z]+"}],
        "runner": {"labels": ["test"]},
        "max_duration_ms": 10000, "queue_ttl_ms": 5000, "output_schema": {}
    })
}

#[tokio::test]
async fn a_personal_command_round_trips() -> Result<()> {
    let w = command_support::world().await?;
    let (me, tok) = token(&w, &["member"]).await?;
    let (err, created) = call(&w, &tok, "command.create", body("mine", "personal")).await;
    assert!(!err, "{created:?}");
    assert_eq!(created["scope"], json!("personal"));
    assert!(created["pending"].is_null());
    let stored = w
        .stores
        .command()
        .get(Scope::User(me), &"mine".parse()?)
        .await?;
    assert!(stored.is_some(), "saved at once");

    let (_, list) = call(&w, &tok, "command.list", json!({})).await;
    let slugs: Vec<&str> = list["items"]
        .as_array()
        .context("a list")?
        .iter()
        .filter_map(|c| c["slug"].as_str())
        .collect();
    assert!(
        slugs.contains(&"mine") && slugs.contains(&"echo-tok"),
        "{slugs:?}"
    );

    let mut changed = body("mine", "personal");
    changed["description"] = json!("Says hello");
    let (err, updated) = call(&w, &tok, "command.update", changed).await;
    assert!(!err, "{updated:?}");
    let (_, got) = call(&w, &tok, "command.get", json!({"slug": "mine"})).await;
    assert_eq!(got["description"], json!("Says hello"));

    let (_, preview) = call(
        &w,
        &tok,
        "command.preview",
        json!({"slug": "mine", "args": {"who": "x1"}}),
    )
    .await;
    assert_eq!(preview["ok"], json!(false), "the pattern: {preview:?}");
    assert_eq!(preview["param"], json!("who"));

    // Someone else's personal command is not there for them.
    let (_, other) = token(&w, &["member"]).await?;
    let (err, _) = call(&w, &other, "command.get", json!({"slug": "mine"})).await;
    assert!(err);

    let (err, deleted) = call(&w, &tok, "command.delete", json!({"slug": "mine"})).await;
    assert!(!err, "{deleted:?}");
    assert_eq!(deleted, json!({"deleted": true, "pending": false}));
    w.db.teardown().await
}

#[tokio::test]
async fn a_space_command_is_only_a_draft_and_only_an_editors() -> Result<()> {
    let w = command_support::world().await?;
    let (_, editor) = token(&w, &["member", "editor"]).await?;
    let (err, created) = call(&w, &editor, "command.create", body("ed-cmd", "space")).await;
    assert!(!err, "{created:?}");
    assert!(created["pending"].is_object(), "a draft: {created:?}");
    assert!(
        w.stores
            .command()
            .get(Scope::Space, &"ed-cmd".parse()?)
            .await?
            .is_none(),
        "nothing approved"
    );
    let (_, member) = token(&w, &["member"]).await?;
    let (err, refused) = call(&w, &member, "command.create", body("m-cmd", "space")).await;
    assert!(err, "{refused:?}");
    // The editor's own draft runs only for an approver or admin author.
    let (err, refused) = call(
        &w,
        &editor,
        "command.test",
        json!({"slug": "ed-cmd", "args": {"who": "a"}}),
    )
    .await;
    assert!(
        err && refused.to_string().contains("approver"),
        "{refused:?}"
    );
    let (err, preview) = call(
        &w,
        &editor,
        "command.preview",
        json!({"slug": "ed-cmd", "args": {"who": "a"}}),
    )
    .await;
    assert!(!err && preview["ok"] == json!(true), "{preview:?}");
    w.db.teardown().await
}

#[tokio::test]
async fn tests_follow_the_api_rules_and_variables_stay_masked() -> Result<()> {
    let w = command_support::world().await?;
    let (_, approver) = token(&w, &["member", "approver"]).await?;
    let (_, member) = token(&w, &["member"]).await?;

    let (_, preview) = call(
        &w,
        &member,
        "command.preview",
        json!({"slug": "echo-tok", "args": {"msg": "hi"}}),
    )
    .await;
    assert_eq!(preview["env"]["TOKEN"], json!("***"), "{preview:?}");

    let args = json!({"slug": "echo-tok", "args": {"msg": "hi"}});
    let (err, ran) = call(&w, &approver, "command.test", args.clone()).await;
    assert!(!err, "{ran:?}");
    assert_eq!(ran["value"], echo_tok_value("hi"), "{ran:?}");
    assert_eq!(ran["draft"], json!(false));
    assert!(!ran.to_string().contains(TOKEN));
    let (err, refused) = call(&w, &member, "command.test", args).await;
    assert!(err, "{refused:?}");

    // An admin's own draft runs before approval (Rozhodnutí 4, as in /api).
    let (_, admin) = token(&w, &["member", "admin"]).await?;
    let (err, _) = call(&w, &admin, "command.create", body("adm-cmd", "space")).await;
    assert!(!err);
    let (err, ran) = call(
        &w,
        &admin,
        "command.test",
        json!({"slug": "adm-cmd", "args": {"who": "you"}}),
    )
    .await;
    assert!(!err, "{ran:?}");
    assert_eq!(
        (ran["value"].clone(), ran["draft"].clone()),
        (json!("hi you"), json!(true))
    );

    // Names only, never a value.
    let (_, vars) = call(&w, &member, "var.list", json!({})).await;
    assert_eq!(vars["items"][0]["name"], json!("TOKEN"), "{vars:?}");
    assert!(!vars.to_string().contains(TOKEN));
    w.db.teardown().await
}

#[tokio::test]
async fn a_bounded_wait_answers_pending_and_the_run_goes_on() -> Result<()> {
    let w = command_support::world().await?;
    let (_, approver) = token(&w, &["member", "approver"]).await?;
    let (err, ran) = call(
        &w,
        &approver,
        "command.test",
        json!({"slug": "sleepy", "wait_s": 1}),
    )
    .await;
    assert!(!err, "{ran:?}");
    assert_eq!(ran["pending"], json!(true), "{ran:?}");
    let id = ran["run_id"].as_str().context("run_id")?.to_owned();
    let until = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let (err, run) = call(&w, &approver, "run.get", json!({"id": id})).await;
        assert!(!err, "{run:?}");
        let text = run.to_string();
        if !["\"queued\"", "\"dispatched\"", "\"running\""]
            .iter()
            .any(|s| text.contains(&format!("\"status\":{s}")))
        {
            assert!(
                text.contains("timed_out"),
                "sleepy outlives its window: {run:?}"
            );
            break;
        }
        assert!(std::time::Instant::now() < until, "never ended: {run:?}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    w.db.teardown().await
}

/// Rozhodnutí 12/Q1: a command still carrying `env_from` is refused by name — personal or a
/// space draft, created or updated — never stored without it.
#[tokio::test]
async fn env_from_is_refused_not_dropped() -> Result<()> {
    let w = command_support::world().await?;
    let (me, editor) = token(&w, &["member", "editor"]).await?;
    for (slug, scope) in [("old-mine", "personal"), ("old-space", "space")] {
        let mut old = body(slug, scope);
        old["env_from"] = json!({"TOKEN": "some-instance"});
        let (err, refused) = call(&w, &editor, "command.create", old).await;
        assert!(err, "{refused:?}");
        assert!(refused.to_string().contains("env_from"), "{refused:?}");
    }
    assert!(
        w.stores
            .command()
            .get(Scope::User(me), &"old-mine".parse()?)
            .await?
            .is_none()
    );
    let (err, created) = call(&w, &editor, "command.create", body("mine", "personal")).await;
    assert!(!err, "{created:?}");
    let mut changed = body("mine", "personal");
    changed["env_from"] = json!({"TOKEN": "some-instance"});
    let (err, refused) = call(&w, &editor, "command.update", changed).await;
    assert!(err && refused.to_string().contains("`vars`"), "{refused:?}");
    w.db.teardown().await
}
