//! A session agent's run on the server (roadmap Fáze 8, Rozhodnutí 8). `agent_tool` hands a
//! session agent's run here:
//!
//! 1. **Open.** A first run writes the session (its id is the run's), its opening message
//!    (`seq` 0, the rendered prompt, delivered as turn 1) and `runs.session_id`. A continuation
//!    (`send`, below) was attached before it started: its prompt is the session's oldest
//!    undelivered message, it resumes the CLI's session (`--resume`) on the runner holding the
//!    workspace (`Placement::runner`) and runs no setup.
//! 2. **Converse** next to the job: every turn's end is recorded (cost to the session, the run
//!    and the message that opened it) and the next queued message, if any, goes in — one at a
//!    time, so each turn answers exactly one message. A message's `ChatItem::User` is written to
//!    the run's live output (stream `input`) before it is sent, so the transcript keeps the
//!    server's order. A new message nudges the loop through the registry
//!    ([`RunRegistry::nudge`](super::RunRegistry::nudge)); a 1 s poll covers a process without
//!    one.
//! 3. **End.** The body records why (`idle`, `exited`, `crash`, `budget`, `timeout`, …); the run's
//!    end settles the session (`store::AgentSessionStore::settle`). The value is fixed
//!    (Rozhodnutí 8/Q2): `{last_text, turns, ended_by, cost_usd}`.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use crate::agent::chat::{self, ChatAuthor};
use crate::command::output;
use crate::exec::{ExecOutcome, Job, OutputLine, SessionIo, Stream};
use crate::model::agent_session::MAX_MESSAGE_BYTES;
use crate::model::{AgentMessage, AgentSession, MessageAuthor, NewSession};
use crate::resolve::agent::PlannedAgent;
use crate::runner::protocol::TurnReport;
use crate::store::{AgentSessionStore, RunOutcome, RunTargetKind, RunVisibility};

use super::Executor;
use super::body::Body;
use super::job_result::refused;
use super::run::{RunLink, RunSpec};

/// How often a session waiting for input looks for a message nobody nudged it about.
const POLL: Duration = Duration::from_secs(1);

/// What a session's run starts from.
pub(super) struct SessionRun {
    pub id: Uuid,
    /// The message the process starts with.
    pub first: AgentMessage,
    /// The CLI's session to resume (a continuation).
    pub resume: Option<String>,
    /// The runner holding the workspace (a continuation).
    pub runner: Option<Uuid>,
    pub idle_timeout_ms: u64,
    pub workspace_ttl_ms: u64,
}

fn internal(e: impl std::fmt::Display) -> Box<Body> {
    Box::new(refused("internal", RunOutcome::Error, &e.to_string()))
}

impl Executor {
    fn sessions(&self) -> AgentSessionStore {
        self.stores.agent_session()
    }

    /// A first run's new session, `prompt` its opening message.
    pub(super) async fn open_session(
        &self,
        spec: &RunSpec,
        run_id: Uuid,
        agent: &PlannedAgent,
        prompt: &str,
    ) -> Result<SessionRun, Box<Body>> {
        let a = &agent.def.spec;
        // The script whose `agent()` started it is the only one that may `agent_send` to it.
        let script = match &spec.parent {
            Some(p) => self
                .stores
                .run()
                .get(&RunVisibility::All, p.id)
                .await
                .map_err(internal)?
                .filter(|(d, _)| d.summary.target_kind == RunTargetKind::Script)
                .map(|(d, _)| d.summary.target_slug.as_str().to_owned()),
            None => None,
        };
        let author = match (&script, &spec.parent) {
            (Some(s), Some(p)) => MessageAuthor::script(spec.caller.user_id, p.id, s),
            _ => MessageAuthor::user(spec.caller.user_id),
        };
        let new = NewSession {
            id: run_id,
            scope: agent.def.scope,
            agent_slug: agent.def.slug.as_str().to_owned(),
            definition_digest: spec.plan.digest.clone(),
            draft: spec.plan.draft.is_some(),
            started_by: spec.caller.user_id,
            started_by_script: script,
            idle_timeout_ms: a.idle_timeout_ms.unwrap_or(a.max_duration_ms),
            workspace_ttl_ms: a.workspace_ttl_ms(),
            prompt: chat::cut(prompt, MAX_MESSAGE_BYTES),
            author,
        };
        let sessions = self.sessions();
        sessions.create(&new).await.map_err(internal)?;
        let first = sessions
            .messages(run_id)
            .await
            .map_err(internal)?
            .into_iter()
            .next()
            .ok_or_else(|| internal("the opening message is missing"))?;
        Ok(SessionRun {
            id: run_id,
            first: AgentMessage {
                text: prompt.to_owned(),
                ..first
            },
            resume: None,
            runner: None,
            idle_timeout_ms: new.idle_timeout_ms,
            workspace_ttl_ms: new.workspace_ttl_ms,
        })
    }

    /// A continuation's session: its oldest queued message becomes the run's.
    pub(super) async fn resume_session(
        &self,
        session: AgentSession,
        run_id: Uuid,
    ) -> Result<SessionRun, Box<Body>> {
        let sessions = self.sessions();
        let first = sessions
            .next_pending(session.id)
            .await
            .map_err(internal)?
            .ok_or_else(|| internal("a continuation without a message"))?;
        sessions
            .deliver(session.id, first.id, run_id)
            .await
            .map_err(internal)?;
        Ok(SessionRun {
            id: session.id,
            first,
            resume: session.cli_session_id,
            runner: session.runner_id,
            idle_timeout_ms: u64::try_from(session.idle_timeout_ms).unwrap_or(0),
            workspace_ttl_ms: u64::try_from(session.workspace_ttl_ms).unwrap_or(0),
        })
    }

    /// Runs a session's job with its conversation alongside; like `dispatch_job`.
    pub(super) async fn dispatch_session(
        &self,
        mut job: Job,
        lines_rx: mpsc::Receiver<OutputLine>,
        link: &RunLink<'_>,
        secrets: Vec<Vec<u8>>,
        max_duration: Duration,
        s: &SessionRun,
    ) -> (ExecOutcome, bool) {
        let (input_tx, input) = mpsc::channel(4);
        let (turns, mut turn_rx) = mpsc::channel(16);
        let (flush_tx, flush_rx) = mpsc::channel(1);
        job.session = Some(SessionIo { input, turns });
        // Weak: the line channel closes when the job's own sender goes, not when this one does.
        let lines = job.lines.as_ref().map(mpsc::Sender::downgrade);
        push_message(&lines, &s.first).await;
        let listener = self.runs.as_ref().map(|r| r.listen_session(s.id));
        let sessions = self.sessions();
        let (sessions, input_tx, lines) = (&sessions, &input_tx, &lines);
        let turn_secrets = secrets.clone();
        let deliver = move || async move {
            let next = match sessions.next_pending(s.id).await {
                Ok(Some(m)) => m,
                Ok(None) => return false,
                Err(e) => {
                    tracing::error!(error = %e, session = %s.id, "reading a session's queue failed");
                    return false;
                }
            };
            if let Err(e) = sessions.deliver(s.id, next.id, link.run_id).await {
                tracing::error!(error = %e, session = %s.id, "delivering a message failed");
                return false;
            }
            push_message(lines, &next).await;
            if input_tx.send(next.text).await.is_ok() {
                return true;
            }
            // The process is gone: the message waits for the session's next run.
            if let Err(e) = sessions.undeliver(next.id).await {
                tracing::error!(error = %e, session = %s.id, "re-queueing a message failed");
            }
            false
        };
        let converse = async {
            let mut waiting = false;
            loop {
                let nudged = async {
                    match &listener {
                        Some(l) => l.notified().await,
                        None => std::future::pending().await,
                    }
                };
                tokio::select! {
                    report = turn_rx.recv() => {
                        // The job ended (its sender went with it).
                        let Some(report) = report else { return };
                        // The turn's chat is in the line channel already (the runner hands on
                        // its lines before its end): stored before the turn counts, so a Stop
                        // right after it cannot drop them with the run's body.
                        let (ack, stored) = oneshot::channel();
                        if flush_tx.send(ack).await.is_ok() {
                            let _ = stored.await;
                        }
                        let report = masked_turn(report, &turn_secrets);
                        if let Err(e) = sessions.record_turn(s.id, link.run_id, &report).await {
                            tracing::error!(error = %e, session = %s.id, "recording a turn failed");
                        }
                        waiting = !deliver().await;
                    }
                    () = nudged, if waiting => waiting = !deliver().await,
                    () = tokio::time::sleep(POLL), if waiting => waiting = !deliver().await,
                }
            }
        };
        let (done, ()) = tokio::join!(
            self.dispatch_job(job, lines_rx, link, secrets, max_duration, Some(flush_rx)),
            converse
        );
        done
    }

    /// Records why the session's run ended and, for a run that ended well, its fixed value.
    pub(super) async fn end_session(&self, s: &SessionRun, body: &mut Body, ended_by: &str) {
        let sessions = self.sessions();
        if let Err(e) = sessions.set_ended_by(s.id, ended_by).await {
            tracing::error!(error = %e, session = %s.id, "recording a session's end failed");
        }
        if let Some(exec) = body.exec.as_mut() {
            exec["session_id"] = json!(s.id);
            exec["ended_by"] = json!(ended_by);
        }
        if body.outcome != RunOutcome::Ok {
            return;
        }
        match sessions.get(s.id).await {
            Ok(Some(row)) => body.value = Some(session_value(&row, ended_by)),
            Ok(None) => {}
            Err(e) => tracing::error!(error = %e, session = %s.id, "reading a session failed"),
        }
    }
}

/// A turn as recorded: its text (the session's `last_text`) masked once more — it arrives as the
/// runner masked it, never trusting the runner (as `agent_result` does for the final text).
fn masked_turn(mut report: TurnReport, secrets: &[Vec<u8>]) -> TurnReport {
    report.text = report.text.map(|t| output::mask_text(&t, secrets));
    report
}

/// A session run's value (Rozhodnutí 8/Q2).
pub fn session_value(s: &AgentSession, ended_by: &str) -> Value {
    json!({
        "last_text": s.last_text,
        "turns": s.turns,
        "ended_by": ended_by,
        "cost_usd": s.cost_usd,
    })
}

/// The JSON Schema of [`session_value`].
pub fn session_value_schema() -> Value {
    json!({
        "type": "object",
        "required": ["last_text", "turns", "ended_by", "cost_usd"],
        "properties": {
            "last_text": {"type": ["string", "null"]},
            "turns": {"type": "integer"},
            "ended_by": {"type": "string"},
            "cost_usd": {"type": "number"},
        },
    })
}

pub fn chat_author(a: &MessageAuthor) -> ChatAuthor {
    ChatAuthor {
        kind: a.kind.to_owned(),
        user_id: a.user_id.map(|u| u.to_string()),
        script: a.script.clone(),
    }
}

/// A message's `ChatItem::User` lines into the run's live output (stream `input`).
async fn push_message(lines: &Option<mpsc::WeakSender<OutputLine>>, m: &AgentMessage) {
    let Some(tx) = lines.as_ref().and_then(mpsc::WeakSender::upgrade) else {
        return;
    };
    let seq = u32::try_from(m.seq).unwrap_or(0);
    for item in chat::user_items(&m.id.to_string(), seq, &chat_author(&m.author), &m.text) {
        let line = OutputLine {
            stream: Stream::Input,
            line: item.to_line(),
        };
        if tx.send(line).await.is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turns_text_is_masked_again_before_it_is_recorded() {
        let report = TurnReport {
            turn: 1,
            text: Some("pw42 and hunter2-long".into()),
            session_id: Some("s".into()),
            ..TurnReport::default()
        };
        let secrets = [b"pw42".to_vec(), b"hunter2-long".to_vec()];
        let r = masked_turn(report, &secrets);
        assert_eq!(r.text.as_deref(), Some("pw42 and ***"));
        assert_eq!(r.session_id.as_deref(), Some("s"), "exact, for --resume");
    }
}
