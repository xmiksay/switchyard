use std::collections::BTreeSet;
use std::time::Duration;

use super::*;
use crate::exec::Placement;
use crate::model::Scope;
use crate::runner::protocol::AgentJob;

const VAR: &str = "scope-var-value-9931";
const TOKEN: &str = "instance-token-4410";
const RUN_TOKEN: &str = "sy_run_abcdef";

fn job(main: JobMain) -> Job {
    Job {
        run_id: uuid::Uuid::nil(),
        name: "x".into(),
        setup: vec![
            SetupStep::Checkout {
                path: "app".into(),
                url: "https://git.example/r.git".into(),
                git_ref: "main".into(),
                depth: Some(1),
                username: None,
                token_var: Some("SY_SETUP_TOKEN_0".into()),
                env: BTreeMap::from([("SY_SETUP_TOKEN_0".into(), TOKEN.into())]),
            },
            SetupStep::Run {
                cwd: "app".into(),
                argv: vec!["/bin/sh".into(), "-e".into(), "-c".into(), "make".into()],
                env: BTreeMap::from([("MY_VAR".into(), VAR.into())]),
                max_duration_ms: 1000,
            },
        ],
        main,
        max_duration: Duration::from_secs(60),
        queue_ttl: Duration::from_secs(1),
        max_output_bytes: 1024,
        mask: BTreeSet::from([
            "SY_SETUP_TOKEN_0".to_owned(),
            "MY_VAR".to_owned(),
            "SY_RUN_TOKEN".to_owned(),
        ]),
        placement: Placement {
            scope: Scope::Space,
            labels: BTreeSet::new(),
            runner: None,
            image: None,
        },
        lines: None,
        session: None,
        setup_reports: None,
    }
}

fn agent_job(prompt: String, env: BTreeMap<String, String>) -> JobMain {
    JobMain::Agent(AgentJob {
        runtime: "claude_code".into(),
        prompt,
        model: "m".into(),
        effort: Some("high".into()),
        max_budget_usd: "1.5".into(),
        system_prompt: Some("be brief".into()),
        output_schema: json!({}),
        allowed_tools: vec!["Read".into()],
        disallowed_tools: vec!["Bash".into()],
        permission_mode: "default".into(),
        files: BTreeMap::from([(".claude/settings.json".into(), "{}".into())]),
        mcp: vec!["cmds".into()],
        env,
        session: None,
    })
}

fn agent() -> JobMain {
    // A secret value that slipped into the prompt is masked too.
    agent_job(
        format!("review word=kolecko {VAR}"),
        BTreeMap::from([
            ("SY_RUN_TOKEN".into(), RUN_TOKEN.into()),
            ("MY_VAR".into(), VAR.into()),
            ("SY_AGENT".into(), "x".into()),
        ]),
    )
}

fn none() -> BTreeSet<String> {
    BTreeSet::new()
}

#[test]
fn an_agents_inputs_show_everything_but_a_secret() {
    let reach = Reach::from([("cmds".into(), vec!["echo-tok".into()])]);
    let v = build(
        &job(agent()),
        &[TOKEN.as_bytes().to_vec()],
        Some(&reach),
        &none(),
    );
    let text = v.to_string();
    for secret in [VAR, TOKEN, RUN_TOKEN] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
    assert_eq!(v["kind"], json!("agent"));
    assert_eq!(v["prompt"], json!("review word=kolecko ***"));
    assert_eq!(v["env"]["SY_RUN_TOKEN"], json!("***"));
    assert_eq!(v["env"]["SY_AGENT"], json!("x"));
    assert_eq!(v["reach"], json!({"cmds": ["echo-tok"]}));
    assert_eq!(v["files"], json!([".claude/settings.json"]));
    assert_eq!(v["setup"][0]["authenticated"], json!(true));
    assert!(v["setup"][0].get("env").is_none());
    assert_eq!(v["setup"][1]["script"], json!("make"));
    assert_eq!(v["setup"][1]["env"]["MY_VAR"], json!("***"));
}

#[test]
fn a_commands_inputs_mask_its_variables_and_hide_its_state() {
    let main = JobMain::Command {
        argv: vec![
            "/bin/sh".into(),
            "-e".into(),
            "-c".into(),
            format!("echo {TOKEN}"),
        ],
        env: BTreeMap::from([
            ("MY_VAR".into(), VAR.into()),
            ("SY_PARAM_N".into(), "3".into()),
            ("SY_STATE_CI_TOK".into(), "\"state-held-token\"".into()),
        ]),
        state_file: false,
    };
    let state = BTreeSet::from(["SY_STATE_CI_TOK".to_owned()]);
    let v = build(&job(main), &[TOKEN.as_bytes().to_vec()], None, &state);
    let text = v.to_string();
    assert!(!text.contains(VAR) && !text.contains(TOKEN), "{text}");
    assert!(!text.contains("state-held-token"), "{text}");
    assert_eq!(v["script"], json!("echo ***"));
    assert_eq!(
        v["env"],
        json!({"MY_VAR": "***", "SY_PARAM_N": "3", "SY_STATE_CI_TOK": STATE})
    );
}

/// A 3-byte scope variable that occurs in the prompt, in `"agent"`, `"checkout"` and in the key
/// `setup`: the shape stays intact, and the prompt is hidden whole rather than masked in place.
#[test]
fn a_short_secret_never_mangles_the_shape_nor_spells_itself_out() {
    const SHORT: &str = "ent";
    let mut j = job(agent_job(
        "present the agent".into(),
        BTreeMap::from([
            ("SHORT".into(), SHORT.into()),
            ("PLAIN".into(), "a client".into()),
            ("SAFE".into(), "kolecko".into()),
        ]),
    ));
    j.mask.insert("SHORT".into());
    let v = build(&j, &[], Some(&Reach::new()), &none());
    assert_eq!(v["kind"], json!("agent"));
    assert_eq!(v["setup"][0]["kind"], json!("checkout"));
    assert_eq!(v["setup"][1]["kind"], json!("run"));
    assert!(v.get("setup").is_some_and(Value::is_array));
    assert_eq!(v["prompt"], json!(CONTAINS_SECRET));
    assert_eq!(v["env"]["SHORT"], json!("***"));
    assert_eq!(v["env"]["PLAIN"], json!(CONTAINS_SECRET));
    assert_eq!(v["env"]["SAFE"], json!("kolecko"));
    assert_eq!(v["system_prompt"], json!("be brief"));
    // No field shows a `***` amid text it would otherwise spell out.
    let text = v.to_string();
    assert!(!text.contains("pres***"), "{text}");
    assert!(!text.contains("cli***"), "{text}");
}

#[test]
fn long_free_text_is_cut_with_a_marker() {
    let long = "é".repeat(MAX_TEXT_BYTES);
    let v = build(
        &job(agent_job(long, BTreeMap::new())),
        &[],
        Some(&Reach::new()),
        &none(),
    );
    let prompt = v["prompt"].as_str().unwrap_or_default();
    assert!(prompt.ends_with(TRUNCATED), "{}", prompt.len());
    assert!(prompt.len() <= MAX_TEXT_BYTES + TRUNCATED.len());
    assert_eq!(cap("short".into()), "short");
}
