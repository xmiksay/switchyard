//! An agent's run (roadmap Fáze 7, design §7.2): its arguments checked (`{prompt?, skill?,
//! vars?}`, `vars` typed by the agent's params), the start-time limits (`max_concurrent`, the
//! agent's `daily_budget_usd`, `SY_AGENT_USER_DAILY_USD`) checked before anything is written so a
//! hook may retry, the prompt and workspace rendered (`agent::prompt`), its setup credentials
//! loaded, a run token minted (sha256 in `runs.run_token_hash`, cleared when the run ends), the
//! first write marked, the job handed to a runner like a command's, and its end recorded with
//! the reported cost (`runs.cost_usd`, `agent_result`).

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::exec::{Job, Placement};
use crate::model::Slug;
use crate::resolve::EndpointPlan;
use crate::resolve::agent::PlannedAgent;
use crate::runner::protocol::{AgentJob, JobMain, SessionJob};
use crate::store::RunOutcome;

use super::Executor;
use super::body::{Body, WRITE_NOT_MARKED};
use super::credentials::RunCredentials;
use super::job_result::{self, refused};
use super::run::{RunLink, RunSpec, Started};
use super::setup::RenderedSetup;

/// Slack on top of an agent's window for recording its end.
const SLACK: Duration = Duration::from_secs(5);

pub use super::agent_args::{AgentArgs, RUN_TOKEN_PREFIX, mint_run_token, parse_args};

/// A refusal before the run starts working: `(error_kind, message)`.
pub type Refusal = (&'static str, String);

impl Executor {
    fn agent_max_duration(&self, agent: &PlannedAgent) -> Duration {
        agent
            .def
            .spec
            .max_duration()
            .min(self.agent_cfg.max_duration)
    }

    /// How long an agent run may live: its queue, its job, the kill's grace, the lease's TTL.
    pub(super) fn agent_window(&self, plan: &EndpointPlan, slug: &Slug) -> Duration {
        match plan.agents.get(slug) {
            Some(a) => {
                a.def.spec.queue_ttl()
                    + self.k8s_start(a.def.spec.runner.image.is_some())
                    + self.agent_max_duration(a)
                    + self.command_cfg.grace
                    + self.lease_slack
                    + SLACK
            }
            None => self.max_duration,
        }
    }

    /// `max_concurrent` and the daily budgets, counting every other run of the agent (and of the
    /// initiator): rows of racing starts already exist, so a race refuses rather than overspends.
    pub async fn agent_limits(
        &self,
        agent: &PlannedAgent,
        initiator: Option<uuid::Uuid>,
        this_run: Option<uuid::Uuid>,
    ) -> Result<(), Refusal> {
        let spec = &agent.def.spec;
        if spec.max_budget_usd > self.agent_cfg.max_budget_usd {
            return Err((
                "invalid_definition",
                format!(
                    "max_budget_usd {} is above the server's SY_AGENT_MAX_BUDGET_USD {}",
                    spec.max_budget_usd, self.agent_cfg.max_budget_usd
                ),
            ));
        }
        let runs = self.stores.run();
        let internal = |e: crate::store::StoreError| ("internal", e.to_string());
        let load = runs
            .agent_load(Some(agent.def.slug.as_str()), None, this_run)
            .await
            .map_err(internal)?;
        if let Some(max) = spec.max_concurrent
            && load.active >= i64::from(max)
        {
            return Err((
                "agent_busy",
                format!(
                    "agent_busy: {} runs already (max_concurrent {max})",
                    load.active
                ),
            ));
        }
        let projected = |spent: f64, active: i64| {
            spent + active as f64 * spec.max_budget_usd + spec.max_budget_usd
        };
        if let Some(daily) = spec.daily_budget_usd
            && projected(load.spent_today, load.active) > daily
        {
            return Err((
                "daily_budget_exceeded",
                format!("daily_budget_exceeded: the agent's daily_budget_usd {daily} is spent"),
            ));
        }
        if let (Some(limit), Some(user)) = (self.agent_cfg.user_daily_usd, initiator) {
            let mine = runs
                .agent_load(None, Some(user), this_run)
                .await
                .map_err(internal)?;
            if projected(mine.spent_today, mine.active) > limit {
                return Err((
                    "daily_budget_exceeded",
                    format!("daily_budget_exceeded: SY_AGENT_USER_DAILY_USD {limit} is spent"),
                ));
            }
        }
        Ok(())
    }

    /// A first run's start: its arguments, its limits, its prompt and its setup — all before
    /// anything is written, so a hook may retry a refusal.
    async fn agent_start(
        &self,
        spec: &RunSpec,
        link: &RunLink<'_>,
        credentials: &RunCredentials,
        agent: &PlannedAgent,
    ) -> Result<(String, RenderedSetup), Box<Body>> {
        let a = &agent.def.spec;
        let refuse =
            |kind: &str, message: &str| Box::new(refused(kind, RunOutcome::Error, message));
        let args = parse_args(&spec.args).map_err(|e| refuse("invalid_args", &e))?;
        if let Some(s) = &args.skill
            && !agent.skills.contains_key(s)
        {
            let message = format!("skill {s:?} is not one of the agent's skills");
            return Err(refuse("invalid_args", &message));
        }
        let params_env =
            crate::command::render::render_params(&agent.params, &args.vars).map_err(|e| {
                let mut body = refuse("invalid_args", &e.to_string());
                if let (Some(exec), Some(param)) = (body.exec.as_mut(), e.param()) {
                    exec["param"] = json!(param);
                }
                body
            })?;
        self.agent_limits(agent, spec.caller.user_id, Some(link.run_id))
            .await
            .map_err(|(kind, message)| refuse(kind, &message))?;
        let vars: BTreeMap<String, Value> = args
            .vars
            .as_object()
            .map(|o| o.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default();
        let prompt =
            crate::agent::prompt::render(a, &vars, args.prompt.as_deref(), args.skill.as_deref());
        let setup = super::setup::render(
            &self.stores,
            agent.def.scope,
            &a.vars,
            &a.setup,
            &agent.setup,
            &params_env,
            credentials,
        )
        .await
        .map_err(|(kind, message)| refuse(kind, &message))?;
        Ok((prompt, setup))
    }

    pub(super) async fn agent_tool(
        &self,
        spec: &RunSpec,
        started: &Started,
        link: &RunLink<'_>,
        credentials: &RunCredentials,
        slug: &Slug,
    ) -> Body {
        let plan = &*spec.plan;
        let Some(agent) = plan.agents.get(slug) else {
            return refused(
                "internal",
                RunOutcome::Error,
                "the agent is not on this plan",
            );
        };
        let a = &agent.def.spec;
        // A session's continuation was attached to its session before it started (Fáze 8).
        let continuing = if a.is_session() {
            match self.stores.agent_session().of_run(link.run_id).await {
                Ok(s) => s,
                Err(e) => return refused("internal", RunOutcome::Error, &e.to_string()),
            }
        } else {
            None
        };
        let (prompt, setup, session) = match continuing {
            Some(existing) => match self.resume_session(existing, link.run_id).await {
                Ok(s) => {
                    // No setup on a continuation, but the process gets its variables again.
                    let no_steps = BTreeMap::new();
                    let vars = match super::setup::render(
                        &self.stores,
                        agent.def.scope,
                        &a.vars,
                        &[],
                        &no_steps,
                        &BTreeMap::new(),
                        credentials,
                    )
                    .await
                    {
                        Ok(v) => v,
                        Err((kind, message)) => return refused(kind, RunOutcome::Error, &message),
                    };
                    (s.first.text.clone(), vars, Some(s))
                }
                Err(body) => return *body,
            },
            None => {
                let (prompt, setup) = match self.agent_start(spec, link, credentials, agent).await {
                    Ok(p) => p,
                    Err(body) => return *body,
                };
                let session = if a.is_session() {
                    match self.open_session(spec, link.run_id, agent, &prompt).await {
                        Ok(s) => Some(s),
                        Err(body) => return *body,
                    }
                } else {
                    None
                };
                (prompt, setup, session)
            }
        };
        let view = super::agent_memory::memory_view(plan, agent);
        let limits = a.memory_limits();
        let memory = match self.memory_job(&view, limits).await {
            Ok(m) => m,
            Err((kind, message)) => return refused(kind, RunOutcome::Error, &message),
        };
        let token = mint_run_token();
        let hash = crate::store::sha256_hex(token.as_bytes());
        if let Err(e) = self.stores.run().set_run_token(link.run_id, &hash).await {
            return refused("internal", RunOutcome::Error, &e.to_string());
        }
        let mut secrets = setup.secrets.clone();
        secrets.push(token.as_bytes().to_vec());
        let mut mask: BTreeSet<String> = setup.mask.clone();
        mask.insert("SY_RUN_TOKEN".into());
        // Fail closed: an unmarked write would let a hook delivery repeat the run (R3/T7).
        if link.mark_write().await.is_err() {
            return refused("write_not_marked", RunOutcome::Error, WRITE_NOT_MARKED);
        }
        let remaining = started.deadline().saturating_duration_since(Instant::now());
        let max_duration = self
            .agent_max_duration(agent)
            .min(remaining.saturating_sub(self.command_cfg.grace));
        let max_output = (a.max_output_bytes as usize).min(self.command_cfg.max_output_bytes);
        let job = AgentJob {
            runtime: a.runtime.clone(),
            prompt,
            model: a.model.clone(),
            effort: a.effort.clone(),
            max_budget_usd: a.max_budget_usd.to_string(),
            system_prompt: a.system_prompt.clone(),
            output_schema: a.output_schema.clone(),
            allowed_tools: a.allowed_tools.clone(),
            disallowed_tools: crate::agent::prompt::disallowed(a),
            permission_mode: a.permission_mode.clone(),
            files: crate::agent::prompt::workspace_files(a, &agent.skills),
            mcp: a.endpoints.iter().cloned().collect(),
            env: setup
                .vars
                .clone()
                .into_iter()
                .chain([
                    ("SY_RUN_TOKEN".to_owned(), token),
                    ("SY_RUN_ID".to_owned(), link.run_id.to_string()),
                    ("SY_AGENT".to_owned(), slug.as_str().to_owned()),
                ])
                .collect(),
            session: session.as_ref().map(|s| SessionJob {
                session_id: s.id,
                idle_timeout_ms: s.idle_timeout_ms,
                workspace_ttl_ms: s.workspace_ttl_ms,
                resume: s.resume.clone(),
            }),
            memory,
        };
        let (lines_tx, lines_rx) = tokio::sync::mpsc::channel(1024);
        // Wired for every agent job: one whose memory is off is refused `disabled` per frame.
        let (memory, server) =
            super::agent_memory::wire(view, link.run_id, limits, secrets.clone());
        let job = Job {
            run_id: link.run_id,
            name: slug.as_str().to_owned(),
            setup: setup.steps,
            main: JobMain::Agent(job),
            max_duration,
            queue_ttl: a.queue_ttl(),
            max_output_bytes: max_output,
            mask,
            placement: Placement {
                scope: agent.def.scope,
                labels: a.runner.labels.clone(),
                runner: session.as_ref().and_then(|s| s.runner),
                image: a.runner.image.clone(),
            },
            lines: Some(lines_tx),
            session: None,
            setup_reports: None,
            memory: Some(memory),
        };
        // What the run token will see (`server::run_token`), not what its starter sees.
        let owner = self.agent_owner(agent.def.scope, spec).await;
        let who =
            super::run_inputs::token_principal(agent.def.scope, link.run_id, &a.endpoints, owner);
        let reach = super::run_inputs::reach(plan, &a.endpoints, &who);
        let vars = super::run_inputs::EnvVars {
            reach: Some(&reach),
            state: BTreeSet::new(),
            params: agent.params.iter().map(|p| p.param.name.clone()).collect(),
        };
        self.record_inputs(&job, &secrets, &vars).await;
        let dispatched = async {
            match &session {
                Some(s) => {
                    self.dispatch_session(job, lines_rx, link, secrets.clone(), max_duration, s)
                        .await
                }
                None => {
                    self.dispatch_job(job, lines_rx, link, secrets.clone(), max_duration, None)
                        .await
                }
            }
        };
        // Every memory frame before `finish` is stored before the run's end is (issue #65).
        let serving = server.serve(self.stores.memory());
        let ((outcome, events_cut), ()) = tokio::join!(dispatched, serving);
        if let Some(s) = &session {
            let (mut body, ended_by) = match job_result::not_finished(outcome, &secrets, max_output)
            {
                Ok(f) => super::agent_result::session_finished(&f, &secrets, max_output),
                Err(body) => {
                    let mut body = *body;
                    let gone = body
                        .error
                        .as_deref()
                        .is_some_and(|e| e.contains(crate::exec::SESSION_GONE));
                    if let (true, Some(exec)) = (gone, body.exec.as_mut()) {
                        exec["error_kind"] = json!("session_gone");
                    }
                    let kind = if gone { "session_gone" } else { "not_started" };
                    (body, kind)
                }
            };
            job_result::events_truncated(&mut body, events_cut);
            // `not_started`: the run's own state says why (settled from it).
            if ended_by != "not_started" {
                self.end_session(s, &mut body, ended_by).await;
            }
            return body;
        }
        let f = match job_result::not_finished(outcome, &secrets, max_output) {
            Ok(f) => f,
            Err(mut body) => {
                job_result::events_truncated(&mut body, events_cut);
                return *body;
            }
        };
        let (mut body, cost) =
            super::agent_result::finished(&f, &a.output_schema, &secrets, max_output);
        job_result::events_truncated(&mut body, events_cut);
        if let Some(cost) = cost
            && let Err(e) = self.stores.run().set_cost(link.run_id, cost).await
        {
            tracing::error!(error = %e, run_id = %link.run_id, "recording an agent's cost failed");
        }
        body
    }
}
