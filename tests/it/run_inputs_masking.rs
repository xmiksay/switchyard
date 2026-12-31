//! What `runs.inputs` never shows (issue #51, round 2): a command's script state (only its
//! variable's name, `<state>`), a scope variable's value — masked in place, never in a key or a
//! structural field like `kind: "agent"`, and not at all when it is under 8 bytes or a number
//! (#72) — and that the control plane's `run.get` and a continued session's run carry the same
//! inputs. Round 3: values the reader knows (the run id, the slug, the params) are recorded as
//! they are, never probed against a secret; `marks` says what was replaced.

use std::collections::BTreeSet;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use switchyard::model::{Scope, StateWrite};
use switchyard::secret::Secret;

use crate::agent_support::{self, session};
use crate::command_support::{self, TOKEN, command, param, test_run};
use crate::common::versions;
use crate::cp_world::{call, token};
use crate::nested_support::World;

async fn detail(w: &World, run_id: &str) -> Value {
    let (status, run) = w
        .json(
            Method::GET,
            &format!("/api/runs/{run_id}"),
            None,
            Some(&w.admin_cookie),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{run:?}");
    run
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

fn run_id(body: &Value) -> Result<String> {
    Ok(body["run_id"].as_str().context("run_id")?.to_owned())
}

#[tokio::test]
async fn a_commands_state_is_named_never_shown() -> Result<()> {
    let w = command_support::world().await?;
    let held = "state-held-token-6612";
    w.stores
        .state()
        .set(
            Scope::Space,
            "ci",
            "tok",
            StateWrite::Value(json!(held)),
            None,
            100,
        )
        .await?;
    let mut reads = command(
        "reads-state",
        &["test -n \"$SY_STATE_CI_TOK\"", "echo 1 > \"$SY_RESULT\""],
        Vec::new(),
    );
    reads.state.read = BTreeSet::from(["ci/tok".to_owned()]);
    versions::put(&w.stores, w.admin_id, vec![versions::command(&reads)]).await?;
    let (_, body) = test_run(&w, &w.admin_cookie, "reads-state", json!({})).await;
    assert_eq!(body["status"], json!("succeeded"), "{body:?}");
    let id = run_id(&body)?;
    let run = detail(&w, &id).await;
    assert_eq!(
        run["inputs"]["env"]["SY_STATE_CI_TOK"],
        json!("<state>"),
        "{run:?}"
    );
    assert!(!run.to_string().contains(held), "{run}");
    let stored = stored_inputs(&w, &id).await?;
    assert!(
        stored.contains("SY_STATE_CI_TOK") && !stored.contains(held),
        "{stored}"
    );
    w.db.teardown().await
}

/// A scope variable in the prompt is masked in place, the structure stays; a 3-letter one (in
/// `"agent"` and the prompt too) is masked nowhere (#72) — only its own variable is `***`.
#[tokio::test]
async fn a_scope_variable_is_masked_in_place_and_a_short_one_not_at_all() -> Result<()> {
    let w = agent_support::world().await?;
    for (name, value) in [("SHORT", "gen"), ("LONG", "generous")] {
        w.stores
            .var()
            .set(
                Scope::Space,
                name,
                &Secret::for_tests(value),
                Some(w.admin_id),
            )
            .await?;
    }
    let mut reviewer = agent_support::reviewer();
    reviewer.vars = ["SHORT".to_owned(), "LONG".to_owned()].into();
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::agent("reviewer", &reviewer)],
    )
    .await?;
    // The run's outcome does not matter: its inputs are recorded before it goes to a runner.
    let (status, body) = agent_support::test_run(
        &w,
        &w.admin_cookie,
        "reviewer",
        json!({"vars": {"scenario": "success", "extra": "generous agent"}}),
    )
    .await;
    assert!(status.is_success(), "{status} {body:?}");
    let id = run_id(&body)?;
    let run = detail(&w, &id).await;
    let inputs = &run["inputs"];
    assert_eq!(inputs["kind"], json!("agent"), "{inputs:?}");
    assert!(inputs["setup"].is_array(), "{inputs:?}");
    let prompt = inputs["prompt"].as_str().unwrap_or_default();
    assert!(prompt.contains("*** agent"), "{prompt}");
    assert_eq!(inputs["env"]["SHORT"], json!("***"));
    assert_eq!(inputs["env"]["LONG"], json!("***"));
    assert!(inputs["marks"].get("/prompt").is_none(), "{inputs:?}");
    assert!(inputs["reach"].is_object(), "{inputs:?}");
    let stored: Value = serde_json::from_str(&stored_inputs(&w, &id).await?)?;
    assert_eq!(&stored, inputs, "the row is what the API shows");
    assert!(!stored.to_string().contains("generous"), "{stored}");
    w.db.teardown().await
}

/// A scope variable `probe-ru` occurs in the slug and in the param: those stay as they are (no
/// oracle), while definition text holding it is masked in place.
#[tokio::test]
async fn known_values_are_recorded_as_they_are() -> Result<()> {
    let w = command_support::world().await?;
    w.stores
        .var()
        .set(
            Scope::Space,
            "SECRET",
            &Secret::for_tests("probe-ru"),
            Some(w.admin_id),
        )
        .await?;
    let mut probe = command(
        "probe-run",
        &["echo 1 > \"$SY_RESULT\""],
        vec![param("target", true)],
    );
    probe.vars.insert("SECRET".into());
    probe.env.insert("DEF".into(), "q-probe-ru-z".into());
    versions::put(&w.stores, w.admin_id, vec![versions::command(&probe)]).await?;
    let (_, body) = test_run(
        &w,
        &w.admin_cookie,
        "probe-run",
        json!({"target": "probe-run-host"}),
    )
    .await;
    assert_eq!(body["status"], json!("succeeded"), "{body:?}");
    let id = run_id(&body)?;
    let inputs = &detail(&w, &id).await["inputs"];
    let env = &inputs["env"];
    assert_eq!(env["SY_RUN_ID"], json!(id), "{inputs:?}");
    assert_eq!(env["SY_COMMAND"], json!("probe-run"));
    assert_eq!(env["target"], json!("probe-run-host"));
    assert_eq!(env["SECRET"], json!("***"));
    assert_eq!(env["DEF"], json!("q-***-z"));
    let marks = &inputs["marks"];
    assert_eq!(marks["/env/SECRET"], json!("masked"), "{marks:?}");
    for known in [
        "/env/SY_RUN_ID",
        "/env/SY_COMMAND",
        "/env/target",
        "/env/DEF",
    ] {
        assert!(marks.get(known).is_none(), "{known}: {marks:?}");
    }
    w.db.teardown().await
}

#[tokio::test]
async fn run_get_on_the_control_plane_carries_the_inputs() -> Result<()> {
    let w = command_support::world().await?;
    let (_, body) = test_run(&w, &w.admin_cookie, "echo-tok", json!({"msg": "hi"})).await;
    assert_eq!(body["status"], json!("succeeded"), "{body:?}");
    let id = run_id(&body)?;
    let (_, admin) = token(&w, &["member", "admin"]).await?;
    let (err, run) = call(&w, &admin, "run.get", json!({"id": id})).await;
    assert!(!err, "{run:?}");
    assert_eq!(run["inputs"]["kind"], json!("command"), "{run:?}");
    assert_eq!(run["inputs"]["env"]["TOKEN"], json!("***"));
    assert_eq!(run["inputs"]["env"]["msg"], json!("hi"));
    assert!(!run.to_string().contains(TOKEN), "{run}");
    w.db.teardown().await
}

#[tokio::test]
async fn a_continued_sessions_run_records_its_own_inputs() -> Result<()> {
    let w = agent_support::world().await?;
    let id = session::start(&w, &w.admin_cookie, "turn", "").await?;
    session::wait(&w, &id, session::turns(1)).await?;
    session::stop(&w, &w.admin_cookie, &id).await;
    session::wait(&w, &id, session::ended).await?;
    let first = detail(&w, &id).await;
    assert_eq!(
        first["inputs"]["session"]["resumed"],
        json!(false),
        "{first:?}"
    );

    let (status, sent) = session::send(&w, &w.admin_cookie, &id, "more scenario:turn").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{sent:?}");
    let next = run_id(&sent)?;
    session::wait(&w, &id, |v| {
        session::ended(v) && v["current_run_id"] == json!(next)
    })
    .await?;
    let run = detail(&w, &next).await;
    let inputs = &run["inputs"];
    assert_eq!(inputs["kind"], json!("agent"), "{run:?}");
    assert_eq!(inputs["session"]["session_id"], json!(id));
    assert_eq!(inputs["session"]["resumed"], json!(true));
    assert_eq!(inputs["env"]["SY_RUN_TOKEN"], json!("***"));
    assert!(inputs["reach"]["cmds"].is_array(), "{inputs:?}");
    w.db.teardown().await
}

/// #72: a short secret is masked nowhere in the transcript either. `ood` (in the scenario's
/// answer "Looks good.") leaves the assistant text as it is, in the chat and the raw `agent`
/// stream alike.
#[tokio::test]
async fn a_short_secret_is_never_masked_in_the_transcript() -> Result<()> {
    let w = agent_support::world().await?;
    w.stores
        .var()
        .set(
            Scope::Space,
            "SHORT",
            &Secret::for_tests("ood"),
            Some(w.admin_id),
        )
        .await?;
    let mut reviewer = agent_support::reviewer();
    reviewer.vars = ["SHORT".to_owned()].into();
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::agent("reviewer", &reviewer)],
    )
    .await?;
    let (status, body) = agent_support::test_run(
        &w,
        &w.admin_cookie,
        "reviewer",
        json!({"vars": {"scenario": "success", "extra": "x"}}),
    )
    .await;
    assert!(status.is_success(), "{status} {body:?}");
    let id = run_id(&body)?;
    let chat = agent_support::stream_lines(&w, &id, "chat").await?;
    let texts: Vec<Value> = chat
        .iter()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["kind"] == json!("text"))
        .map(|v| v["text"].clone())
        .collect();
    assert_eq!(texts, [json!("Looks good.")], "{chat:?}");
    let agent = agent_support::stream_lines(&w, &id, "agent").await?;
    assert!(agent.iter().any(|l| l.contains("Looks good.")), "{agent:?}");
    w.db.teardown().await
}
