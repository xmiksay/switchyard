//! A command's run (roadmap Fáze 4, 6, 7): the arguments rendered to the parameters'
//! variables (`command::render`), the scope variables it names (`vars`, Fáze 12) and the setup
//! credentials loaded, the declared
//! state keys read (`command_state`), the first write marked
//! (any command run, even one declared `read` (issue #52), counts as a write for retries — a hook
//! delivery is never retried past it), the job
//! handed to the backend ([`crate::exec::CommandExecutor`]: a runner), `running` recorded when
//! its process starts, live output stored as it comes (`command_output`), and what the process
//! did recorded in `runs.exec` — its output masked against every credential it was given and cut
//! to `max_output_bytes` (`command::output`), whatever the runner already did.
//!
//! How the job's end becomes the run's outcome and value is `job_result` (Rozhodnutí 7/Q6–R7/Q7:
//! the value is `$SY_RESULT` checked against `output_schema`); the `$SY_STATE` writes of a
//! successful run are applied last (`command_state`).

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use serde_json::json;
use tokio::sync::oneshot;

use crate::command::output;
use crate::exec::{ExecOutcome, Job, Placement};
use crate::model::Slug;
use crate::resolve::EndpointPlan;
use crate::resolve::draft::DraftCommand;
use crate::resolve::plan::ToolTarget;
use crate::runner::protocol::JobMain;
use crate::store::RunOutcome;

use super::Executor;
use super::body::{Body, WRITE_NOT_MARKED};
use super::command_state;
use super::credentials::RunCredentials;
use super::job_result::{self, refused};
use super::run::{RunLink, RunSpec, Started};

/// Slack on top of a command's window for recording its end.
const SLACK: Duration = Duration::from_secs(5);

impl Executor {
    fn command_max_duration(&self, def: &crate::model::CommandDef) -> Duration {
        def.max_duration.min(self.command_cfg.max_duration)
    }

    /// How long a command run may live: its queue, its process, the kill's grace, the lease's
    /// TTL (the runner's queue and lease, Fáze 6).
    pub(super) fn command_window(&self, plan: &EndpointPlan, slug: &Slug) -> Duration {
        match plan.commands.get(slug) {
            Some(c) => {
                c.def.queue_ttl
                    + self.k8s_start(c.def.runner.image.is_some())
                    + self.command_max_duration(&c.def)
                    + self.command_cfg.grace
                    + self.lease_slack
                    + SLACK
            }
            None => self.max_duration,
        }
    }

    /// The command window of a tool that ends in a command — directly or through nested
    /// endpoints — so a nested parent does not cut it at `SY_RUN_MAX_DURATION`; `None` otherwise.
    pub(super) fn command_window_of(
        &self,
        plan: &EndpointPlan,
        target: &ToolTarget,
    ) -> Option<Duration> {
        match target {
            ToolTarget::Command(slug) => Some(self.command_window(plan, slug)),
            ToolTarget::Agent(slug) => Some(self.agent_window(plan, slug)),
            ToolTarget::Nested { endpoint, tool } => {
                let inner = plan.nested.get(endpoint)?;
                self.command_window_of(inner, &inner.tool(tool)?.target)
            }
            ToolTarget::Method { .. } | ToolTarget::Script(_) => None,
        }
    }

    pub(super) async fn command_tool(
        &self,
        spec: &RunSpec,
        started: &Started,
        link: &RunLink<'_>,
        credentials: &RunCredentials,
        slug: &Slug,
    ) -> Body {
        let plan = &*spec.plan;
        let Some(command) = plan.commands.get(slug) else {
            return refused(
                "internal",
                RunOutcome::Error,
                "the command is not on this plan",
            );
        };
        if let Some((kind, message)) = draft_refusal(plan, slug) {
            return refused(kind, RunOutcome::Denied, &message);
        }
        let rendered = match crate::command::render(&command.def, &spec.args) {
            Ok(r) => r,
            Err(e) => {
                let mut body = refused("invalid_args", RunOutcome::Error, &e.to_string());
                if let (Some(exec), Some(param)) = (body.exec.as_mut(), e.param()) {
                    exec["param"] = json!(param);
                }
                return body;
            }
        };
        let mut env: BTreeMap<String, String> = command
            .def
            .env
            .iter()
            .chain(rendered.params_env.iter())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        // Recorded as they are (`runtime::run_inputs`): the reader knows the params.
        let params_vars: BTreeSet<String> = rendered.params_env.keys().cloned().collect();
        env.insert("SY_RUN_ID".into(), link.run_id.to_string());
        env.insert("SY_COMMAND".into(), command.def.slug.as_str().to_owned());
        let setup = match super::setup::render(
            &self.stores,
            command.def.scope,
            &command.def.vars,
            &command.def.setup,
            &command.setup,
            &rendered.params_env,
            credentials,
        )
        .await
        {
            Ok(s) => s,
            Err((kind, message)) => return refused(kind, RunOutcome::Error, &message),
        };
        env.extend(setup.vars.clone());
        let secrets: Vec<Vec<u8>> = setup.secrets.clone();
        let mask: BTreeSet<String> = setup.mask.clone();
        let part = crate::model::StatePartition {
            scope: plan.scope,
            layer: plan.draft.as_ref().map(|d| d.layer),
        };
        let state_read =
            match command_state::read(&self.stores.state(), part, &command.def.state).await {
                Ok(r) => r,
                Err((kind, message)) => return refused(kind, RunOutcome::Error, &message),
            };
        // Recorded by name only (`runtime::run_inputs::STATE`): state may hold a token.
        let state_vars: BTreeSet<String> = state_read.env.keys().cloned().collect();
        env.extend(state_read.env.clone());
        // Fail closed: an unmarked write would let a hook delivery repeat the side effect (R3/T7).
        if link.mark_write().await.is_err() {
            return refused("write_not_marked", RunOutcome::Error, WRITE_NOT_MARKED);
        }
        let remaining = started.deadline().saturating_duration_since(Instant::now());
        let max_duration = self
            .command_max_duration(&command.def)
            .min(remaining.saturating_sub(self.command_cfg.grace));
        let max_output =
            (command.def.max_output_bytes as usize).min(self.command_cfg.max_output_bytes);
        let (lines_tx, lines_rx) = tokio::sync::mpsc::channel(1024);
        let job = Job {
            run_id: link.run_id,
            name: command.def.slug.as_str().to_owned(),
            setup: setup.steps,
            main: JobMain::Command {
                argv: rendered.argv,
                env,
                state_file: !command.def.state.write.is_empty(),
            },
            max_duration,
            queue_ttl: command.def.queue_ttl,
            max_output_bytes: max_output,
            mask,
            placement: Placement {
                scope: command.def.scope,
                labels: command.def.runner.labels.clone(),
                runner: None,
                image: command.def.runner.image.clone(),
            },
            lines: Some(lines_tx),
            session: None,
            setup_reports: None,
            memory: None,
        };
        let vars = super::run_inputs::EnvVars {
            reach: None,
            state: state_vars,
            params: params_vars,
        };
        self.record_inputs(&job, &secrets, &vars).await;
        let (outcome, events_cut) = self
            .dispatch_job(job, lines_rx, link, secrets.clone(), max_duration, None)
            .await;
        let f = match job_result::not_finished(outcome, &secrets, max_output) {
            Ok(f) => f,
            Err(mut body) => {
                job_result::events_truncated(&mut body, events_cut);
                return *body;
            }
        };
        let mut body =
            job_result::command_finished(&f, &command.def.output_schema, &secrets, max_output);
        job_result::events_truncated(&mut body, events_cut);
        if body.outcome == RunOutcome::Ok && !command.def.state.write.is_empty() {
            self.apply_state(
                &mut body,
                &f,
                part,
                command,
                &state_read,
                &secrets,
                max_output,
            )
            .await;
        }
        body
    }

    /// Hands `job` to the backend: `running` when its first process starts, live output stored
    /// up to `job.max_output_bytes` per stream (`true`: a stream was cut); `flush` stores what
    /// came so far on request (a session's turn).
    pub(super) async fn dispatch_job(
        &self,
        job: Job,
        lines_rx: tokio::sync::mpsc::Receiver<crate::exec::OutputLine>,
        link: &RunLink<'_>,
        secrets: Vec<Vec<u8>>,
        max_duration: Duration,
        flush: Option<tokio::sync::mpsc::Receiver<super::command_output::FlushRequest>>,
    ) -> (ExecOutcome, bool) {
        let live = super::command_output::consume(
            lines_rx,
            link.run_id,
            self.stores.run(),
            link.events.clone(),
            secrets,
            job.max_output_bytes,
            flush,
        );
        let (tx, rx) = oneshot::channel();
        let runs = self.stores.run();
        let grace = self.command_cfg.grace;
        let running = async {
            if rx.await.is_ok() {
                let deadline = chrono::Utc::now()
                    + chrono::Duration::from_std(max_duration + grace + SLACK)
                        .unwrap_or_else(|_| chrono::Duration::zero());
                if let Err(e) = runs.begin_running(link.run_id, deadline).await {
                    tracing::error!(error = %e, run_id = %link.run_id, "marking a run running failed");
                }
            }
        };
        let (outcome, (), cut) = tokio::join!(self.commands.execute(job, tx), running, live);
        (outcome, cut)
    }

    /// `$SY_STATE` of a successful run, applied all or nothing; a problem fails the run.
    #[allow(clippy::too_many_arguments)]
    async fn apply_state(
        &self,
        body: &mut Body,
        f: &crate::exec::Finished,
        part: crate::model::StatePartition,
        command: &crate::resolve::command::PlannedCommand,
        read: &command_state::StateRead,
        secrets: &[Vec<u8>],
        max: usize,
    ) {
        let fail = |body: &mut Body, kind: &str, message: String| {
            body.outcome = RunOutcome::Error;
            body.value = None;
            body.error = Some(format!("{kind}: {message}"));
            if let Some(exec) = body.exec.as_mut() {
                exec["error_kind"] = json!(kind);
            }
        };
        let Some(raw) = &f.state else { return };
        let text = output::finish(raw, max, secrets);
        if text.truncated {
            return fail(
                body,
                "state_invalid",
                format!("$SY_STATE is larger than {max} bytes"),
            );
        }
        let writes = match command_state::parse(
            &text.text,
            &command.def.state,
            self.state_limits.max_value_bytes,
        ) {
            Ok(w) => w,
            Err(e) => return fail(body, "state_invalid", e),
        };
        let batch = command_state::batch(writes, &read.versions);
        match self
            .stores
            .state()
            .apply_batch(part, &batch, self.state_limits.max_keys)
            .await
        {
            Ok(crate::store::BatchOutcome::Applied) => {
                if let Some(exec) = body.exec.as_mut() {
                    exec["state_written"] = json!(batch.len());
                }
            }
            Ok(crate::store::BatchOutcome::Conflict(key)) => fail(
                body,
                "state_conflict",
                format!("state {key:?} changed since the run read it; nothing was written"),
            ),
            Ok(crate::store::BatchOutcome::KeyLimit) => fail(
                body,
                "state_key_limit",
                "the state key limit (SY_STATE_MAX_KEYS) was reached; nothing was written".into(),
            ),
            Err(crate::store::StoreError::DraftLayerGone) => fail(
                body,
                crate::model::DRAFT_LAYER_GONE,
                format!(
                    "{}; nothing was written",
                    crate::model::DRAFT_LAYER_GONE_MESSAGE
                ),
            ),
            Err(e) => fail(body, "state_unavailable", e.to_string()),
        }
    }
}

/// A draft run's rules for this command (Rozhodnutí 4/O2, §4/B1): `(kind, message)` if refused.
pub(crate) fn draft_refusal(plan: &EndpointPlan, slug: &Slug) -> Option<(&'static str, String)> {
    let draft = plan.draft.as_ref()?;
    match draft.commands.get(slug) {
        Some(DraftCommand::Approved { callable: true }) | Some(DraftCommand::Unapproved) => None,
        Some(DraftCommand::Approved { callable: false }) => Some((
            "draft_call_denied",
            format!(
                "draft_call_denied: the draft's author may not run command {:?}",
                slug.as_str()
            ),
        )),
        Some(DraftCommand::Refused(_)) | None => Some((
            "draft_call_denied",
            format!(
                "draft_call_denied: command {:?} is not approved; only an approver or admin \
                 author may run it before approval",
                slug.as_str()
            ),
        )),
    }
}
