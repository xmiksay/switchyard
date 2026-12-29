//! What `runs.inputs` never shows (issue #51, round 2): a command's script state (only its
//! variable's name, `<state>`), a short scope variable — which hides the whole free-text field
//! it occurs in instead of being masked in place, and never mangles a key or a structural field
//! like `kind: "agent"` — and that the control plane's `run.get` and a continued session's run
//! carry the same inputs. Round 3: values the reader knows (the run id, the slug, the params) are
//! recorded as they are, never probed against a short secret; `marks` says what was replaced.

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

const CONTAINS_SECRET: &str = "*** (contains a secret)";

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

/// A 3-letter scope variable that occurs in the prompt and in `"agent"`: the structure stays,
/// the prompt is hidden whole (no `***` amid known text to spell the value out).
#[tokio::test]
async fn a_short_scope_variable_hides_its_field_and_keeps_the_shape() -> Result<()> {
    let w = agent_support::world().await?;
    let short = "gen";
    w.stores
        .var()
        .set(
            Scope::Space,
            "SHORT",
            &Secret::for_tests(short),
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
    // The run's outcome does not matter: its inputs are recorded before it goes to a runner.
    let (status, body) = agent_support::test_run(
        &w,
        &w.admin_cookie,
        "reviewer",
        json!({"vars": {"scenario": "success", "extra": "generous"}}),
    )
    .await;
    assert!(status.is_success(), "{status} {body:?}");
    let id = run_id(&body)?;
    let run = detail(&w, &id).await;
    let inputs = &run["inputs"];
    assert_eq!(inputs["kind"], json!("agent"), "{inputs:?}");
    assert!(inputs["setup"].is_array(), "{inputs:?}");
    assert_eq!(inputs["prompt"], json!(CONTAINS_SECRET));
    assert_eq!(inputs["env"]["SHORT"], json!("***"));
    assert!(inputs["reach"].is_object(), "{inputs:?}");
    let stored: Value = serde_json::from_str(&stored_inputs(&w, &id).await?)?;
    assert_eq!(&stored, inputs, "the row is what the API shows");
    assert!(!stored.to_string().contains("generous"), "{stored}");
    w.db.teardown().await
}

/// A 1-byte scope variable `-` occurs in every run id, in the slug and in the param: those stay
/// as they are (no oracle), while definition text holding it is hidden whole.
#[tokio::test]
async fn known_values_are_recorded_as_they_are() -> Result<()> {
    let w = command_support::world().await?;
    w.stores
        .var()
        .set(
            Scope::Space,
            "SHORT",
            &Secret::for_tests("-"),
            Some(w.admin_id),
        )
        .await?;
    let mut probe = command(
        "probe-run",
        &["echo 1 > \"$SY_RESULT\""],
        vec![param("target", true)],
    );
    probe.vars.insert("SHORT".into());
    probe.env.insert("DEF".into(), "q-z".into());
    versions::put(&w.stores, w.admin_id, vec![versions::command(&probe)]).await?;
    let (_, body) = test_run(
        &w,
        &w.admin_cookie,
        "probe-run",
        json!({"target": "host-a"}),
    )
    .await;
    assert_eq!(body["status"], json!("succeeded"), "{body:?}");
    let id = run_id(&body)?;
    let inputs = &detail(&w, &id).await["inputs"];
    let env = &inputs["env"];
    assert_eq!(env["SY_RUN_ID"], json!(id), "{inputs:?}");
    assert_eq!(env["SY_COMMAND"], json!("probe-run"));
    assert_eq!(env["target"], json!("host-a"));
    assert_eq!(env["SHORT"], json!("***"));
    assert_eq!(env["DEF"], json!(CONTAINS_SECRET));
    let marks = &inputs["marks"];
    assert_eq!(marks["/env/DEF"], json!("secret"), "{marks:?}");
    assert_eq!(marks["/env/SHORT"], json!("masked"));
    for known in ["/env/SY_RUN_ID", "/env/SY_COMMAND", "/env/target"] {
        assert!(marks.get(known).is_none(), "{known}: {marks:?}");
    }
    assert!(!inputs.to_string().contains("q-z"), "{inputs}");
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

/// #59: the transcript treats a short secret as the inputs do. `ood` (in the scenario's answer
/// "Looks good.") hides the assistant text whole in the chat — never `g***` amid known text —,
/// and the raw `agent` stream's line carries the same hidden field.
#[tokio::test]
async fn a_short_secret_hides_its_transcript_field_whole() -> Result<()> {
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
    assert_eq!(texts, [json!(CONTAINS_SECRET)], "{chat:?}");
    let agent = agent_support::stream_lines(&w, &id, "agent").await?;
    let answer = agent
        .iter()
        .find(|l| l.contains("\"assistant\"") && l.contains("\"text\""))
        .context("the assistant's text line")?;
    assert!(answer.contains(CONTAINS_SECRET), "{answer}");
    for line in chat.iter().chain(&agent) {
        assert!(!line.contains("g***") && !line.contains("ood"), "{line}");
    }
    w.db.teardown().await
}
