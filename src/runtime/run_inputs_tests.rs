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
        files: BTreeMap::from([(".claude/skills/s/SKILL.md".into(), "x".into())]),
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

fn with_reach(reach: &Reach) -> EnvVars<'_> {
    EnvVars {
        reach: Some(reach),
        ..EnvVars::default()
    }
}

#[test]
fn an_agents_inputs_show_everything_but_a_secret() {
    let reach = Reach::from([("cmds".into(), vec!["echo-tok".into()])]);
    let v = build(
        &job(agent()),
        &[TOKEN.as_bytes().to_vec()],
        &with_reach(&reach),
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
    assert_eq!(v["files"], json!([".claude/skills/s/SKILL.md"]));
    assert_eq!(v["setup"][0]["authenticated"], json!(true));
    assert!(v["setup"][0].get("env").is_none());
    assert_eq!(v["setup"][1]["script"], json!("make"));
    assert_eq!(v["setup"][1]["env"]["MY_VAR"], json!("***"));
    assert_eq!(
        v["marks"],
        json!({"/env/MY_VAR": "masked", "/env/SY_RUN_TOKEN": "masked", "/setup/1/env/MY_VAR": "masked"})
    );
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
    let vars = EnvVars {
        state: BTreeSet::from(["SY_STATE_CI_TOK".to_owned()]),
        params: BTreeSet::from(["SY_PARAM_N".to_owned()]),
        ..EnvVars::default()
    };
    let v = build(&job(main), &[TOKEN.as_bytes().to_vec()], &vars);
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
    let v = build(&j, &[], &with_reach(&Reach::new()));
    assert_eq!(v["kind"], json!("agent"));
    assert_eq!(v["setup"][0]["kind"], json!("checkout"));
    assert_eq!(v["setup"][1]["kind"], json!("run"));
    assert!(v.get("setup").is_some_and(Value::is_array));
    assert_eq!(v["prompt"], json!(CONTAINS_SECRET));
    assert_eq!(v["env"]["SHORT"], json!("***"));
    assert_eq!(v["env"]["PLAIN"], json!(CONTAINS_SECRET));
    assert_eq!(v["env"]["SAFE"], json!("kolecko"));
    assert_eq!(v["marks"]["/prompt"], json!("secret"));
    assert_eq!(v["marks"]["/env/PLAIN"], json!("secret"));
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
        &with_reach(&Reach::new()),
    );
    let prompt = v["prompt"].as_str().unwrap_or_default();
    assert!(prompt.ends_with(TRUNCATED), "{}", prompt.len());
    assert!(prompt.len() <= MAX_TEXT_BYTES);
    assert_eq!(v["marks"]["/prompt"], json!("truncated"));
    assert_eq!(cap("short"), ("short".to_owned(), None));
}

/// A short secret that is a substring of the run id, of `SY_COMMAND` or of a param value never
/// hides those fields: the reader knows them, so hiding them would answer "is the secret in
/// here?". Definition text holding it is still hidden whole, and the value shows nowhere else.
#[test]
fn values_the_reader_knows_are_never_probed() {
    const SHORT: &str = "4f";
    let run_id = uuid::Uuid::parse_str("4f2a9c1e-0000-4000-8000-000000000000").unwrap_or_default();
    let mut j = job(JobMain::Command {
        argv: vec!["/bin/sh".into(), "-e".into(), "-c".into(), "deploy".into()],
        env: BTreeMap::from([
            ("SY_RUN_ID".into(), run_id.to_string()),
            ("SY_COMMAND".into(), "x4fy".into()),
            ("TARGET".into(), "host-4f".into()),
            ("GREETING".into(), "hi 4f".into()),
            ("SHORT".into(), SHORT.into()),
        ]),
        state_file: false,
    });
    j.run_id = run_id;
    j.setup.push(SetupStep::Run {
        cwd: "app".into(),
        argv: vec!["/bin/sh".into(), "-e".into(), "-c".into(), "true".into()],
        env: BTreeMap::from([("TARGET".into(), "host-4f".into())]),
        max_duration_ms: 1000,
    });
    j.mask.insert("SHORT".into());
    let vars = EnvVars {
        params: BTreeSet::from(["TARGET".to_owned()]),
        ..EnvVars::default()
    };
    let v = build(&j, &[], &vars);
    assert_eq!(v["env"]["SY_RUN_ID"], json!(run_id.to_string()));
    assert_eq!(v["env"]["SY_COMMAND"], json!("x4fy"));
    assert_eq!(v["env"]["TARGET"], json!("host-4f"));
    assert_eq!(v["setup"][2]["env"]["TARGET"], json!("host-4f"));
    // Definition text still is a probe target, so it is hidden whole.
    assert_eq!(v["env"]["GREETING"], json!(CONTAINS_SECRET));
    assert_eq!(v["env"]["SHORT"], json!("***"));
    // Neither the secret nor an in-place mask shows anywhere but in the known values.
    let mut rest = v.clone();
    for k in ["SY_RUN_ID", "SY_COMMAND", "TARGET"] {
        rest["env"][k] = json!("");
    }
    rest["setup"][2]["env"]["TARGET"] = json!("");
    let text = rest.to_string();
    assert!(!text.contains(SHORT), "{text}");
    assert!(!text.contains("hi ***"), "{text}");
    assert!(v["marks"].get("/env/TARGET").is_none());
    assert!(v["marks"].get("/env/SY_RUN_ID").is_none());
}

/// A param that literally reads like a marker is not one: only `marks` says what was replaced.
#[test]
fn a_value_looking_like_a_marker_is_not_marked() {
    let main = JobMain::Command {
        argv: vec!["/bin/sh".into(), "-e".into(), "-c".into(), "true".into()],
        env: BTreeMap::from([
            ("P".into(), STATE.into()),
            ("Q".into(), CONTAINS_SECRET.into()),
            ("R".into(), format!("x{TRUNCATED}")),
        ]),
        state_file: false,
    };
    let vars = EnvVars {
        params: BTreeSet::from(["P".to_owned(), "Q".to_owned(), "R".to_owned()]),
        ..EnvVars::default()
    };
    let v = build(&job(main), &[], &vars);
    assert_eq!(v["env"]["P"], json!(STATE));
    for k in ["/env/P", "/env/Q", "/env/R"] {
        assert!(v["marks"].get(k).is_none(), "{k}: {}", v["marks"]);
    }
    assert_eq!(token("a/b~c"), "a~1b~0c");
}

fn tool(name: &str) -> crate::resolve::plan::PlannedTool {
    crate::resolve::plan::PlannedTool {
        name: name.into(),
        input_schema: json!({}),
        target: crate::resolve::plan::ToolTarget::Script(slug(name)),
        budgets: crate::model::Budgets::default(),
        gate: BTreeSet::new(),
    }
}

fn slug(s: &str) -> Slug {
    s.parse().expect("a valid test slug")
}

fn user(claims: &[&str]) -> Principal {
    let claims: Vec<String> = claims.iter().map(|c| (*c).to_owned()).collect();
    Principal::user(
        uuid::Uuid::nil(),
        std::sync::Arc::new(crate::authz::Perms::parse(&claims)),
        crate::authz::EndpointGrants::All,
    )
}

/// The reach is what the run token sees: a tool gated on a space endpoint the principal may not
/// call is not listed (`EndpointPlan::visible_tools`).
#[test]
fn the_reach_leaves_out_tools_the_run_token_cannot_see() {
    let mut nested = EndpointPlan::for_tests("cmds", Vec::new(), Vec::new());
    let mut gated = tool("gated");
    gated.gate.insert(slug("space-ep"));
    nested.tools = vec![tool("open"), gated];
    let mut plan = EndpointPlan::for_tests("agent", Vec::new(), Vec::new());
    plan.nested
        .insert(slug("cmds"), std::sync::Arc::new(nested));
    let endpoints = BTreeSet::from(["cmds".to_owned(), "gone".to_owned()]);
    assert_eq!(
        reach(&plan, &endpoints, &user(&["member"])),
        Reach::from([
            ("cmds".into(), vec!["open".into()]),
            ("gone".into(), vec![])
        ])
    );
    let caller = user(&["member", "endpoint.space-ep.call"]);
    assert_eq!(reach(&plan, &endpoints, &caller)["cmds"], ["open", "gated"]);
    let run_token = Principal::run_token(uuid::Uuid::nil(), BTreeSet::from([slug("cmds")]));
    assert_eq!(reach(&plan, &endpoints, &run_token)["cmds"], ["open"]);
}

/// #59: a personal agent's reach is its owner's view narrowed to the agent's endpoints — not its
/// starter's (the CLI sees every gated tool) —, and none of the owner's gated tools when the
/// account gate gave no owner; a space agent's is the run's own.
#[test]
fn the_reach_principal_is_the_run_tokens() {
    let mut nested = EndpointPlan::for_tests("cmds", Vec::new(), Vec::new());
    let mut gated = tool("gated");
    gated.gate.insert(slug("space-ep"));
    nested.tools = vec![tool("open"), gated];
    let mut plan = EndpointPlan::for_tests("agent", Vec::new(), Vec::new());
    plan.nested
        .insert(slug("cmds"), std::sync::Arc::new(nested));
    let endpoints = BTreeSet::from(["cmds".to_owned(), "not a slug".to_owned()]);
    let owner_id = uuid::Uuid::new_v4();
    let run = uuid::Uuid::new_v4();

    let owner = user(&["member", "endpoint.space-ep.call"]);
    let who = token_principal(Scope::User(owner_id), run, &endpoints, Some(owner));
    assert_eq!(who.user_id(), Some(owner_id));
    assert_eq!(
        who.endpoint_grants,
        crate::authz::EndpointGrants::Only(BTreeSet::from([slug("cmds")]))
    );
    assert_eq!(reach(&plan, &endpoints, &who)["cmds"], ["open", "gated"]);

    let refused = token_principal(Scope::User(owner_id), run, &endpoints, None);
    assert_eq!(reach(&plan, &endpoints, &refused)["cmds"], ["open"]);

    let space = token_principal(Scope::Space, run, &endpoints, Some(user(&["admin"])));
    assert_eq!(reach(&plan, &endpoints, &space)["cmds"], ["open"]);
}

/// The caller stands in for the gate only when they are the owner with the snapshot's rights.
#[test]
fn the_owner_calling_needs_no_second_gate_lookup() {
    use crate::credential::Delegation;
    let me = user(&["member", "endpoint.x.call"]);
    let Some(owner) = me.user_id() else {
        panic!("a user")
    };
    assert_eq!(
        caller_as_owner(owner, &me, &Delegation::None),
        Some(me.clone())
    );
    assert_eq!(
        caller_as_owner(uuid::Uuid::new_v4(), &me, &Delegation::None),
        None
    );
    let idp = Delegation::IdpToken {
        token: crate::secret::Secret::for_tests("t"),
        token_hash: [0; 32],
        subject: "s".into(),
        user_id: owner,
        expires_at: chrono::Utc::now(),
    };
    assert_eq!(caller_as_owner(owner, &me, &idp), None, "its own claim");
}
