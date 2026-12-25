//! Commands and approval (roadmap Fáze 4, Rozhodnutí 4 and 6): a personal command is its owner's
//! alone, a draft is never run in production, an unapproved command is test-run only by its approver/admin author
//! (O2), a read endpoint never lists one (O3), `env_from` names only application instances, a
//! change of such an instance cascades up to the command and everything above it, and a script
//! reaches only the commands of its manifest. Skipped without `TEST_DATABASE_URL`.

mod command_support;
mod common;
mod fixture;
mod nested_support;
mod trigger_support;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use switchyard::model::ObjectKind;

use command_support::{test_run, world};

fn draft_body(slug: &str) -> Value {
    json!({
        "slug": slug, "scope": "space",
        "script": ["echo \"$word\""],
        "runner": {"labels": ["test"]},
        "params": [{"name": "word", "type": "string", "required": true}],
        "max_duration_ms": 5000, "queue_ttl_ms": 5000, "output_schema": {}
    })
}

#[tokio::test]
async fn a_personal_command_is_its_owners_alone() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    let (_, cookie) = w.cookie(&["member"]).await?;
    let mut body = draft_body("mine");
    body["scope"] = json!("personal");
    let (status, body) = w
        .json(
            Method::POST,
            "/api/commands",
            None,
            Some(&cookie),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body:?}");
    assert!(body["pending"].is_null(), "personal: no draft {body:?}");
    let (_, other) = w.cookie(&["member"]).await?;
    let (status, _) = w
        .json(Method::GET, "/api/commands/mine", None, Some(&other), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // Without a runner selector there is no command at all.
    let mut body = draft_body("no-runner");
    body["scope"] = json!("personal");
    body.as_object_mut().map(|o| o.remove("runner"));
    let (status, _) = w
        .json(
            Method::POST,
            "/api/commands",
            None,
            Some(&cookie),
            Some(body),
        )
        .await;
    assert!(status.is_client_error(), "{status}");
    w.db.teardown().await
}

#[tokio::test]
async fn an_editor_previews_but_never_runs_an_unapproved_command() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    let (_, editor) = w.cookie(&["member", "editor"]).await?;
    let (status, body) = w
        .json(
            Method::POST,
            "/api/commands",
            None,
            Some(&editor),
            Some(draft_body("echo-draft")),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body:?}");
    assert!(
        body["pending"].is_object(),
        "a space write is a draft: {body:?}"
    );

    let (status, preview) = w
        .json(
            Method::POST,
            "/api/commands/echo-draft/preview",
            None,
            Some(&editor),
            Some(json!({"args": {"word": "hi"}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(preview["script"], json!(["echo \"$word\""]));
    assert_eq!(preview["env"]["word"], json!("hi"));

    let (status, _) = test_run(&w, &editor, "echo-draft", json!({"word": "hi"})).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "O2: an editor has the preview only"
    );
    // Not its author: no draft run at all, approver or not.
    let (_, approver) = w.cookie(&["member", "approver"]).await?;
    let (status, _) = test_run(&w, &approver, "echo-draft", json!({"word": "hi"})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // Never approved: production does not know it.
    let (_, token) = w.user_token(&["member", "endpoint.cmds.call"]).await?;
    let tools = w.tools(&token, "cmds").await.expect("tools");
    assert!(!tools.contains("echo-draft"));
    w.db.teardown().await
}

#[tokio::test]
async fn an_approver_author_test_runs_their_draft() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    let (_, approver) = w.cookie(&["member", "approver", "editor"]).await?;
    let (status, body) = w
        .json(
            Method::POST,
            "/api/commands",
            None,
            Some(&approver),
            Some(draft_body("echo-mine")),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body:?}");
    let (status, body) = test_run(&w, &approver, "echo-mine", json!({"word": "draft"})).await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert_eq!(body["draft"], json!(true));
    assert_eq!(body["exec"]["stdout"], json!("$ echo \"$word\"\ndraft\n"));
    // O6: an approver's draft runs on a space runner.
    assert_eq!(body["exec"]["runner"]["name"], json!("test-runner"));
    w.db.teardown().await
}

#[tokio::test]
async fn a_read_endpoint_never_lists_a_command() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    let cookie = w.admin_cookie.clone();
    let (status, body) = w
        .json(
            Method::POST,
            "/api/endpoints",
            None,
            Some(&cookie),
            Some(
                json!({"slug": "ro", "scope": "space", "write_ceiling": "read",
                        "items": [{"command": "echo-tok"}]}),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body:?}");
    assert!(body.to_string().contains("write"), "{body:?}");
    w.db.teardown().await
}

#[tokio::test]
async fn env_from_names_only_an_application_instance() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    let cookie = w.admin_cookie.clone();
    let mut body = draft_body("uses-none");
    body["env_from"] = json!({"TOKEN": "svc-inst"});
    let (status, body) = w
        .json(
            Method::POST,
            "/api/commands",
            None,
            Some(&cookie),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body:?}");
    assert!(body.to_string().contains("token"), "{body:?}");
    w.db.teardown().await
}

#[tokio::test]
async fn an_env_from_instance_change_cascades_to_the_command() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    let cookie = w.admin_cookie.clone();
    let (status, body) = w
        .json(
            Method::PUT,
            "/api/instances/tok-inst",
            None,
            Some(&cookie),
            Some(json!({"service": "svc", "authorization": "tok", "scopes": ["more"]})),
        )
        .await;
    assert!(status.is_success(), "{status} {body:?}");
    let sets = switchyard::versioning::change_sets(&w.stores).await?;
    let pending: Vec<(ObjectKind, String)> = sets
        .iter()
        .flat_map(|s| s.entries.iter())
        .map(|e| (e.pending.kind, e.pending.slug.as_str().to_owned()))
        .collect();
    for (kind, slug) in [
        (ObjectKind::Instance, "tok-inst"),
        (ObjectKind::Command, "echo-tok"),
        (ObjectKind::Script, "uses-cmd"),
        (ObjectKind::Endpoint, "cmds"),
    ] {
        assert!(
            pending.contains(&(kind, slug.to_owned())),
            "{kind} {slug} did not cascade: {pending:?}"
        );
    }
    w.db.teardown().await
}

#[tokio::test]
async fn a_script_reaches_only_its_manifest() -> Result<()> {
    let Some(w) = world().await? else {
        return Ok(());
    };
    let cookie = w.admin_cookie.clone();
    // A personal script cannot name a space command.
    let (status, body) = w
        .json(
            Method::POST,
            "/api/scripts",
            None,
            Some(&cookie),
            Some(json!({"slug": "mine", "source": "1", "commands": ["echo-tok"]})),
        )
        .await;
    assert!(status.is_client_error(), "{status} {body:?}");
    // A space script calling a command outside its manifest gets `not_declared`.
    let script = trigger_support::script(
        switchyard::model::Scope::Space,
        "undeclared",
        r#"match command("fail", #{}).await { Ok(v) => #{ ok: v }, Err(e) => #{ err: e } }"#,
        &[],
        &[],
    );
    common::versions::put(
        &w.stores,
        w.admin_id,
        vec![common::versions::script(&script)],
    )
    .await?;
    let plan = switchyard::resolve::build_script_plan(
        &w.stores,
        switchyard::model::Scope::Space,
        &nested_support::slug("undeclared"),
    )
    .await?;
    let result = w
        .state
        .executor()
        .run(switchyard::runtime::RunSpec {
            plan: std::sync::Arc::new(plan),
            tool: "undeclared".into(),
            args: json!({}),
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
        })
        .await?;
    assert_eq!(
        result.value.expect("value")["err"]["kind"],
        json!("not_declared")
    );
    w.db.teardown().await
}
