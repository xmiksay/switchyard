//! What a command's or agent's run was given (issue #51), as `runs.inputs` records it: built from
//! the job exactly as it goes to the runner, so the run detail shows the rendered prompt or
//! script, not a template to fill in by hand.
//!
//! Never a secret (I4): a variable the job masks (a scope variable, a setup credential, the run
//! token) is shown as `***` under its name, a checkout's credential only as `authenticated`, and
//! every string is masked once more against every secret value of the run — a value that slipped
//! into a prompt, a script or a URL is `***` too.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::command::output;
use crate::exec::Job;
use crate::resolve::EndpointPlan;
use crate::resolve::agent::PlannedAgent;
use crate::runner::protocol::{JobMain, SetupStep};

/// Endpoint slug → the names of the tools the agent reaches there.
pub(crate) type Reach = BTreeMap<String, Vec<String>>;

/// The tools of each endpoint `agent` names, as its plan has them.
pub(crate) fn reach(plan: &EndpointPlan, agent: &PlannedAgent) -> Reach {
    agent
        .def
        .spec
        .endpoints
        .iter()
        .map(|e| {
            let tools = plan
                .nested
                .iter()
                .find(|(slug, _)| slug.as_str() == e)
                .map(|(_, p)| p.tools.iter().map(|t| t.name.clone()).collect())
                .unwrap_or_default();
            (e.clone(), tools)
        })
        .collect()
}

impl super::Executor {
    /// Records `job`'s inputs on its run before it goes to a runner. A failure is logged, not a
    /// refusal: the run's audit record (snapshot, input, output, events) stands without them.
    pub(super) async fn record_inputs(
        &self,
        job: &Job,
        secrets: &[Vec<u8>],
        reach: Option<&Reach>,
    ) {
        let inputs = build(job, secrets, reach);
        if let Err(e) = self.stores.run().set_inputs(job.run_id, inputs).await {
            tracing::error!(error = %e, run_id = %job.run_id, "recording a run's inputs failed");
        }
    }
}

/// The shell text of a `/bin/sh -e -c <script>` argv.
fn script_of(argv: &[String]) -> Option<&str> {
    argv.last().map(String::as_str)
}

/// `job`'s inputs, masked against `secrets` (raw values) and every masked variable of the job.
pub(crate) fn build(job: &Job, secrets: &[Vec<u8>], reach: Option<&Reach>) -> Value {
    let env = |e: &BTreeMap<String, String>| -> Value {
        let shown: Map<String, Value> = e
            .iter()
            .map(|(k, v)| {
                let v = if job.mask.contains(k) {
                    output::MASK
                } else {
                    v
                };
                (k.clone(), json!(v))
            })
            .collect();
        Value::Object(shown)
    };
    let setup: Vec<Value> = job
        .setup
        .iter()
        .map(|s| match s {
            SetupStep::Checkout {
                path,
                url,
                git_ref,
                depth,
                username,
                token_var,
                env: _,
            } => json!({
                "kind": "checkout",
                "path": path,
                "url": url,
                "git_ref": git_ref,
                "depth": depth,
                "username": username,
                "authenticated": token_var.is_some(),
            }),
            SetupStep::Run {
                cwd,
                argv,
                env: e,
                max_duration_ms,
            } => json!({
                "kind": "run",
                "cwd": cwd,
                "script": script_of(argv),
                "env": env(e),
                "max_duration_ms": max_duration_ms,
            }),
        })
        .collect();
    let mut inputs = match &job.main {
        JobMain::Command {
            argv,
            env: e,
            state_file,
        } => json!({
            "kind": "command",
            "script": script_of(argv),
            "env": env(e),
            "state_file": state_file,
        }),
        JobMain::Agent(a) => json!({
            "kind": "agent",
            "prompt": a.prompt,
            "system_prompt": a.system_prompt,
            "model": a.model,
            "effort": a.effort,
            "max_budget_usd": a.max_budget_usd,
            "permission_mode": a.permission_mode,
            "allowed_tools": a.allowed_tools,
            "disallowed_tools": a.disallowed_tools,
            "files": a.files.keys().collect::<Vec<_>>(),
            "reach": reach.cloned().unwrap_or_else(|| {
                a.mcp.iter().map(|e| (e.clone(), Vec::new())).collect()
            }),
            "env": env(&a.env),
            "session": a.session.as_ref().map(|s| json!({
                "session_id": s.session_id,
                "resumed": s.resume.is_some(),
            })),
        }),
    };
    inputs["setup"] = Value::Array(setup);
    inputs["max_duration_ms"] = json!(job.max_duration.as_millis() as u64);
    let mut all: Vec<Vec<u8>> = secrets.to_vec();
    all.extend(job.mask_values().into_iter().map(String::into_bytes));
    all.retain(|s| !s.is_empty());
    output::mask_json(inputs, &all)
}

#[cfg(test)]
mod tests {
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

    fn agent() -> JobMain {
        JobMain::Agent(AgentJob {
            runtime: "claude_code".into(),
            // A secret value that slipped into the prompt is masked too.
            prompt: format!("review word=kolecko {VAR}"),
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
            env: BTreeMap::from([
                ("SY_RUN_TOKEN".into(), RUN_TOKEN.into()),
                ("MY_VAR".into(), VAR.into()),
                ("SY_AGENT".into(), "x".into()),
            ]),
            session: None,
        })
    }

    #[test]
    fn an_agents_inputs_show_everything_but_a_secret() {
        let reach = Reach::from([("cmds".into(), vec!["echo-tok".into()])]);
        let v = build(&job(agent()), &[TOKEN.as_bytes().to_vec()], Some(&reach));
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
    fn a_commands_inputs_mask_its_variables() {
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
            ]),
            state_file: false,
        };
        let v = build(&job(main), &[TOKEN.as_bytes().to_vec()], None);
        assert!(!v.to_string().contains(VAR) && !v.to_string().contains(TOKEN));
        assert_eq!(v["script"], json!("echo ***"));
        assert_eq!(v["env"], json!({"MY_VAR": "***", "SY_PARAM_N": "3"}));
    }
}
