//! A command's run (roadmap Fáze 4, Fáze 6): the arguments rendered to the parameters'
//! variables (`command::render`), the `env_from` credentials loaded, the first write marked
//! (every command is a write, Rozhodnutí 4/O3 — a hook delivery is never retried past it), the job
//! handed to the backend ([`crate::exec::CommandExecutor`]: a runner), `running` recorded when
//! its process starts, live output stored as it comes (`command_output`), and what the process
//! did recorded in `runs.exec` — its output masked against every credential it was given and cut
//! to `max_output_bytes` (`command::output`), whatever the runner already did.
//!
//! A finished process is a finished run whatever its exit code: `ok` for 0, `error` otherwise
//! (its output still the value), `timeout` past `max_duration`. A job no runner took within its
//! `queue_ttl` is `expired`, one whose runner went away `interrupted`, both with no outcome.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::command::output;
use crate::exec::{CommandJob, ExecOutcome, Placement};
use crate::model::Slug;
use crate::resolve::EndpointPlan;
use crate::resolve::draft::DraftCommand;
use crate::resolve::plan::ToolTarget;
use crate::secret::Secret;
use crate::store::{RunOutcome, RunState};

use super::Executor;
use super::body::{Body, WRITE_NOT_MARKED};
use super::credentials::RunCredentials;
use super::run::{RunLink, RunSpec, Started};

/// Slack on top of a command's window for recording its end.
const SLACK: Duration = Duration::from_secs(5);

impl Executor {
    fn command_max_duration(&self, def: &crate::model::CommandDef) -> Duration {
        def.max_duration.min(self.command_cfg.max_duration)
    }

    /// How long a command run may live: its queue, its process, the kill's grace, the lease's
    /// TTL (T4, Fáze 6).
    pub(super) fn command_window(&self, plan: &EndpointPlan, slug: &Slug) -> Duration {
        match plan.commands.get(slug) {
            Some(c) => {
                c.def.queue_ttl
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
        let mut env: BTreeMap<String, Secret> = command
            .def
            .env
            .iter()
            .chain(rendered.params_env.iter())
            .map(|(k, v)| (k.clone(), Secret::from_raw(v.clone())))
            .collect();
        env.insert(
            "SY_RUN_ID".into(),
            Secret::from_raw(link.run_id.to_string()),
        );
        env.insert(
            "SY_COMMAND".into(),
            Secret::from_raw(command.def.slug.as_str().to_owned()),
        );
        let mut mask = Vec::new();
        for (var, instance) in &command.env_from {
            match credentials.raw_for(instance).await {
                Ok(secret) => {
                    mask.push(secret.clone());
                    env.insert(var.clone(), secret);
                }
                Err(e) => {
                    let message = format!("env_from {var}: {e}");
                    return refused("credential", RunOutcome::Error, &message);
                }
            }
        }
        // Fail closed: an unmarked write would let a hook delivery repeat the side effect (T7).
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
        let job = CommandJob {
            run_id: link.run_id,
            command: command.def.slug.as_str().to_owned(),
            argv: rendered.argv,
            env,
            max_duration,
            queue_ttl: command.def.queue_ttl,
            max_output_bytes: max_output,
            mask: command.env_from.keys().cloned().collect(),
            placement: Placement {
                scope: command.def.scope,
                labels: command.def.runner.labels.clone(),
            },
            lines: Some(lines_tx),
        };
        let secrets: Vec<Vec<u8>> = mask
            .iter()
            .map(|s| s.expose_for_process().as_bytes().to_vec())
            .collect();
        let live = super::command_output::consume(
            lines_rx,
            link.run_id,
            self.stores.run(),
            link.events.clone(),
            secrets.clone(),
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
                    tracing::error!(error = %e, run_id = %link.run_id, "marking a command running failed");
                }
            }
        };
        let (outcome, (), ()) = tokio::join!(self.commands.execute(job, tx), running, live);
        finished(outcome, &secrets, max_output)
    }
}

/// The body of a command run that never reached its process.
fn refused(kind: &str, outcome: RunOutcome, message: &str) -> Body {
    Body {
        outcome,
        error: Some(message.to_owned()),
        exec: Some(json!({"backend": "runner", "error_kind": kind})),
        ..Body::default()
    }
}

/// What a backend reported, as the run records it.
fn finished(outcome: ExecOutcome, secrets: &[Vec<u8>], max: usize) -> Body {
    let mut exec = json!({"backend": "runner"});
    let f = match outcome {
        ExecOutcome::Expired => {
            exec["error_kind"] = json!("expired");
            return Body {
                status: Some(RunState::Expired),
                error: Some("expired: no runner took it within the command's queue_ttl".to_owned()),
                exec: Some(exec),
                ..Body::default()
            };
        }
        ExecOutcome::SpawnFailed(message) => {
            let kind = if message.starts_with("runners_disabled") {
                "runners_disabled"
            } else {
                "spawn_failed"
            };
            exec["error_kind"] = json!(kind);
            let message = output::mask_text(&message, secrets);
            return Body {
                error: Some(format!("spawn_failed: {message}")),
                exec: Some(exec),
                ..Body::default()
            };
        }
        ExecOutcome::Interrupted { kind, runner } => {
            exec["error_kind"] = json!(kind);
            if let Some(r) = runner {
                exec["runner"] = json!({"id": r.id, "name": r.name});
                exec["lease_id"] = json!(r.lease);
            }
            return Body {
                status: Some(RunState::Interrupted),
                error: Some(format!("interrupted: {kind}: the runner went away mid-run")),
                exec: Some(exec),
                ..Body::default()
            };
        }
        ExecOutcome::Finished(f) => f,
    };
    if let Some(r) = &f.runner {
        exec["runner"] = json!({"id": r.id, "name": r.name});
        exec["lease_id"] = json!(r.lease);
    }
    let stdout = output::finish(&f.stdout, max, secrets);
    let stderr = output::finish(&f.stderr, max, secrets);
    let (outcome, error, kind) = if f.timed_out {
        (
            RunOutcome::Timeout,
            Some("timeout: the process passed its max_duration and was killed".to_owned()),
            Some("timeout"),
        )
    } else if f.exit_code == Some(0) {
        (RunOutcome::Ok, None, None)
    } else {
        let why = match (f.exit_code, f.signal) {
            (Some(code), _) => format!("the process exited with code {code}"),
            (None, Some(sig)) => format!("the process was killed by signal {sig}"),
            (None, None) => "the process ended without an exit code".to_owned(),
        };
        (RunOutcome::Error, Some(why), Some("exit"))
    };
    let truncated = json!({"stdout": stdout.truncated, "stderr": stderr.truncated});
    exec["exit_code"] = json!(f.exit_code);
    exec["signal"] = json!(f.signal);
    exec["killed_by"] = json!(f.timed_out.then_some("timeout"));
    exec["stdout_bytes"] = json!(stdout.bytes);
    exec["stderr_bytes"] = json!(stderr.bytes);
    exec["truncated"] = truncated.clone();
    exec["queued_ms"] = json!(f.queued.as_millis() as u64);
    exec["duration_ms"] = json!(f.duration.as_millis() as u64);
    if let Some(kind) = kind {
        exec["error_kind"] = json!(kind);
    }
    let value: Value = json!({
        "exit_code": f.exit_code,
        "signal": f.signal,
        "stdout": stdout.text,
        "stderr": stderr.text,
        "duration_ms": f.duration.as_millis() as u64,
        "truncated": truncated,
    });
    Body {
        outcome,
        value: Some(value),
        error,
        exec: Some(exec),
        ..Body::default()
    }
}

/// A draft run's rules for this command (Rozhodnutí 4/O2, B1): `(kind, message)` if refused.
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
