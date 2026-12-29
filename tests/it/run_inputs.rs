//! A run shows what it was given (issue #51): `GET /api/runs/{id}`'s `inputs` holds a command's
//! rendered script and environment and an agent's rendered prompt, files and reach — every scope
//! variable, the run token and a checkout's credential only as `***` or a flag, in the response
//! and in the row alike — and a checkout's step result with the commit the runner reported
//! (protocol v4). Whoever cannot read the run cannot read its inputs.

use std::collections::BTreeSet;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use switchyard::model::{CheckoutStep, GitRef, Origin, Scope, Service, SetupStep};

use crate::agent_support;
use crate::command_support::{self, TOKEN, all_run_text, command, test_run};
use crate::common::versions;
use crate::exec_support::git;
use crate::nested_support::{World, slug};

async fn detail(w: &World, cookie: &str, run_id: &str) -> (StatusCode, Value) {
    w.json(
        Method::GET,
        &format!("/api/runs/{run_id}"),
        None,
        Some(cookie),
        None,
    )
    .await
}

/// The `inputs` column as the database holds it.
async fn stored_inputs(w: &World, run_id: &str) -> Result<String> {
    use sea_orm::{ConnectionTrait, Statement};
    let row =
        w.db.conn
            .query_one(Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Postgres,
                "SELECT inputs::text AS t FROM runs WHERE id = $1",
                [run_id.parse::<uuid::Uuid>()?.into()],
            ))
            .await?
            .context("the run's row")?;
    Ok(row.try_get::<Option<String>>("", "t")?.unwrap_or_default())
}

#[tokio::test]
async fn a_command_runs_inputs_show_its_script_with_the_variable_masked() -> Result<()> {
    let w = command_support::world().await?;
    let (_, body) = test_run(&w, &w.admin_cookie, "echo-tok", json!({"msg": "hi there"})).await;
    assert_eq!(body["status"], json!("succeeded"), "{body:?}");
    let run_id = body["run_id"].as_str().context("run_id")?.to_owned();
    let (status, run) = detail(&w, &w.admin_cookie, &run_id).await;
    assert_eq!(status, StatusCode::OK, "{run:?}");
    let inputs = &run["inputs"];
    assert_eq!(inputs["kind"], json!("command"), "{inputs:?}");
    assert!(
        inputs["script"]
            .as_str()
            .is_some_and(|s| s.contains("printf 'out:%s:%s' \"$TOKEN\" \"$msg\"")),
        "{inputs:?}"
    );
    assert_eq!(inputs["env"]["TOKEN"], json!("***"), "the scope variable");
    assert_eq!(inputs["env"]["GREETING"], json!("hello"));
    assert_eq!(inputs["env"]["msg"], json!("hi there"), "the param");
    assert_eq!(inputs["setup"], json!([]));
    assert!(!run.to_string().contains(TOKEN), "{run}");
    let stored = stored_inputs(&w, &run_id).await?;
    assert!(
        stored.contains("hi there") && !stored.contains(TOKEN),
        "{stored}"
    );

    // Not readable for someone who cannot read the run: the same 404 as the run.
    let (_, member) = w.cookie(&["member"]).await?;
    let (status, _) = detail(&w, &member, &run_id).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    w.db.teardown().await
}

#[tokio::test]
async fn a_checkout_records_its_commit_and_never_its_token() -> Result<()> {
    let w = command_support::world().await?;
    let token = "git-secret-5150";
    let basic = {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{token}"))
    };
    let server = git::serve(Some(format!("Basic {basic}"))).await;
    let base_url: url::Url = server.origin.parse()?;
    let gitsvc = Service {
        scope: Scope::Space,
        slug: slug("gitsvc"),
        base_url: base_url.clone(),
        origin_allowlist: BTreeSet::from([Origin::of(&base_url)?]),
        default_headers: Default::default(),
        timeout_ms: 5000,
        max_concurrency: 1,
        rate_limit_per_min: None,
        max_response_bytes: 1000,
    };
    versions::put(&w.stores, w.admin_id, vec![versions::service(&gitsvc, &[])]).await?;
    let cookie = w.admin_cookie.clone();
    for (path, body) in [
        (
            "/api/authorizations",
            json!({"slug": "git-tok", "scope": "space", "kind": "token", "credential": token}),
        ),
        (
            "/api/instances",
            json!({"slug": "git-inst", "scope": "space", "service": "gitsvc", "authorization": "git-tok"}),
        ),
    ] {
        let (status, b) = w
            .json(Method::POST, path, None, Some(&cookie), Some(body))
            .await;
        assert!(status.is_success(), "{status} {b:?}");
    }
    versions::approve_all(&w.stores, w.admin_id).await?;
    let mut clone = command(
        "clone",
        &["printf '\"%s\"' \"$(git -C app rev-parse HEAD)\" > \"$SY_RESULT\""],
        Vec::new(),
    );
    clone.setup = vec![SetupStep::Checkout(CheckoutStep {
        url: server.url.clone(),
        git_ref: GitRef::Static("main".into()),
        path: "app".into(),
        depth: None,
        auth: Some("git-inst".into()),
        username: None,
    })];
    versions::put(&w.stores, w.admin_id, vec![versions::command(&clone)]).await?;
    let (_, body) = test_run(&w, &cookie, "clone", json!({})).await;
    assert_eq!(body["status"], json!("succeeded"), "{body:?}");
    let head = body["value"].as_str().context("the HEAD the command saw")?;
    let run_id = body["run_id"].as_str().context("run_id")?.to_owned();

    let (_, run) = detail(&w, &cookie, &run_id).await;
    let step = &run["inputs"]["setup"][0];
    assert_eq!(step["kind"], json!("checkout"), "{run:?}");
    assert_eq!(step["url"], json!(server.url));
    assert_eq!(step["git_ref"], json!("main"));
    assert_eq!(step["authenticated"], json!(true));
    assert_eq!(step["result"]["exit_code"], json!(0), "{step:?}");
    assert_eq!(
        step["result"]["commit"],
        json!(head),
        "the commit the runner reported"
    );
    let text = all_run_text(&w).await?;
    assert!(
        !text.contains(token) && !text.contains(&basic),
        "the git credential reached a run"
    );
    assert!(!run.to_string().contains(token) && !run.to_string().contains(&basic));
    w.db.teardown().await
}

#[tokio::test]
async fn an_agent_runs_inputs_show_its_rendered_prompt_and_reach() -> Result<()> {
    let w = agent_support::world().await?;
    let (status, body) = agent_support::test_run(
        &w,
        &w.admin_cookie,
        "reviewer",
        json!({"vars": {"scenario": "success", "extra": "kolecko"}}),
    )
    .await;
    assert!(status.is_success(), "{status} {body:?}");
    assert_eq!(body["status"], json!("succeeded"), "{body:?}");
    let run_id = body["run_id"].as_str().context("run_id")?.to_owned();
    let (_, run) = detail(&w, &w.admin_cookie, &run_id).await;
    let inputs = &run["inputs"];
    assert_eq!(inputs["kind"], json!("agent"), "{run:?}");
    let prompt = inputs["prompt"].as_str().context("the prompt")?;
    assert!(
        prompt.starts_with("scenario:success real_home:") && prompt.ends_with(" kolecko"),
        "the template rendered with its params: {prompt}"
    );
    assert_eq!(inputs["model"], json!("claude-fake"));
    assert_eq!(inputs["allowed_tools"], json!(["Read", "mcp__sy-cmds__*"]));
    let reach = inputs["reach"]["cmds"].as_array().context("the reach")?;
    assert!(reach.contains(&json!("echo-tok")), "{reach:?}");
    let files = inputs["files"].as_array().context("the files")?;
    for f in [
        ".claude/agents/reader.md",
        ".claude/skills/review-pr/SKILL.md",
    ] {
        assert!(files.contains(&json!(f)), "{f} not in {files:?}");
    }
    assert!(
        !files.contains(&json!(".claude/settings.json")),
        "an untrusted workspace's settings are ignored (#49): {files:?}"
    );
    assert_eq!(inputs["env"]["SY_RUN_TOKEN"], json!("***"));
    let stored = stored_inputs(&w, &run_id).await?;
    assert!(
        !stored.contains("sy_run_") && !run.to_string().contains("sy_run_"),
        "the run token reached the inputs"
    );
    w.db.teardown().await
}

/// #59: a setup step still running when its run is cancelled reads `interrupted`, not "not run";
/// the steps after it stay without a result. `RunStore::get` (the session poll, the API's other
/// callers) leaves `inputs` out; only `get_with_inputs` (`GET /api/runs/{id}`) reads it.
#[tokio::test]
async fn a_setup_step_running_at_cancel_is_interrupted() -> Result<()> {
    use std::time::Duration;
    use switchyard::model::{Access, EndpointItem, RunStep};
    use switchyard::store::RunVisibility;

    let w = command_support::world().await?;
    let step = |script: &str| {
        SetupStep::Run(RunStep {
            script: vec![script.to_owned()],
            cwd: String::new(),
            env: Default::default(),
            vars: Default::default(),
            max_duration_ms: 30_000,
        })
    };
    let mut slow = command("slow-setup", &["true"], Vec::new());
    slow.max_duration = Duration::from_secs(30);
    slow.setup = vec![step("true"), step("sleep 30"), step("true")];
    let mut ep = crate::nested_support::endpoint(
        Scope::Space,
        "slow",
        vec![EndpointItem::Command(slug("slow-setup"))],
    );
    ep.write_ceiling = Access::Write;
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::command(&slow), versions::endpoint(&ep)],
    )
    .await?;
    let (_, token) = w.user_token(&["member", "endpoint.slow.call"]).await?;
    let (status, body) = w
        .json(
            Method::POST,
            "/api/v1/slow/slow-setup?wait=0",
            Some(&token),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body:?}");
    let run_id = body["run_id"].as_str().context("run_id")?.to_owned();
    let id: uuid::Uuid = run_id.parse()?;
    // Step 0 reported: step 1 (`sleep 30`) is the one running.
    let reported = |inputs: &Value| inputs["setup"][0]["result"].is_object();
    let mut inputs = Value::Null;
    for _ in 0..100 {
        inputs = w
            .stores
            .run()
            .get_with_inputs(&RunVisibility::All, id)
            .await?
            .and_then(|(d, _)| d.inputs)
            .unwrap_or_default();
        if reported(&inputs) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(reported(&inputs), "{inputs}");
    let (status, _) = w
        .json(
            Method::POST,
            &format!("/api/v1/runs/{run_id}/cancel"),
            Some(&token),
            None,
            None,
        )
        .await;
    assert!(status.is_success());
    let done = command_support::wait_run(&w, &token, &run_id, Duration::from_secs(5)).await;
    assert_eq!(done["status"], json!("cancelled"), "{done:?}");
    // The mark is written off the lease's loop: give it a moment.
    for _ in 0..100 {
        let (_, run) = detail(&w, &w.admin_cookie, &run_id).await;
        inputs = run["inputs"].clone();
        if inputs["setup"][1]["result"].is_object() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let setup = &inputs["setup"];
    assert_eq!(setup[0]["result"]["exit_code"], json!(0), "{setup}");
    assert_eq!(setup[1]["result"]["interrupted"], json!(true), "{setup}");
    assert_eq!(setup[1]["result"]["exit_code"], Value::Null, "{setup}");
    assert!(setup[2].get("result").is_none(), "never ran: {setup}");

    let (detail_only, _) = w
        .stores
        .run()
        .get(&RunVisibility::All, id)
        .await?
        .context("the run")?;
    assert_eq!(detail_only.inputs, None, "get leaves the inputs out");
    w.db.teardown().await
}
