//! The server's runs in flight (roadmap 2d, R2d/T3): each run is a `tokio` task registered here, so it
//! outlives the request that started it (`?wait=` → `202`), can be cancelled from another request
//! or the sweeper, and streams its events to SSE subscribers. A concrete type, not a trait: it is
//! in-process task bookkeeping for one replica; the `Executor` seam arrives with commands (F4).
//!
//! Events are kept per run as well as broadcast, so a subscriber that arrives late still sees
//! every `call` / `child` event before `done` (2d has no persistent `run_events`; a finished run
//! answers from its row).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tokio::sync::{Notify, broadcast, watch};
use uuid::Uuid;

use crate::store::{RunOutcome, RunState};

use super::partial::{BatchEntry, ItemOutcome};
use super::{Executor, ExecutorError, RunResult, RunSpec};

/// A cap on the events kept for late subscribers; a run past it streams only live ones.
const MAX_KEPT_EVENTS: usize = 1000;

/// One live event of a run tree (`/api/v1/runs/{id}/events`).
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum RunEvent {
    /// An upstream call finished (`seq` is the run's own `run_calls.seq`).
    Call {
        run_id: Uuid,
        seq: usize,
        name: String,
        ok: bool,
        status_code: Option<u16>,
    },
    /// A child run started (a nested tool, an `endpoint()` call).
    Child { run_id: Uuid, parent_run_id: Uuid },
    /// One line of a command's live output, masked (Fáze 6; also in `run_events`).
    Output {
        run_id: Uuid,
        seq: u32,
        stream: crate::exec::Stream,
        line: String,
    },
    /// The root run ended.
    Done {
        run_id: Uuid,
        status: RunState,
        outcome: Option<RunOutcome>,
    },
}

impl RunEvent {
    pub fn call(run_id: Uuid, entry: &BatchEntry) -> Self {
        let status_code = match &entry.outcome {
            ItemOutcome::Ok(o) | ItemOutcome::BudgetCut(_, o) => {
                o.pages.last().map(|p| p.status.as_u16())
            }
            ItemOutcome::Failed(e) => e
                .attempt()
                .and_then(|a| a.pages.last().map(|p| p.status.as_u16())),
            ItemOutcome::NotAttempted(_) => None,
        };
        RunEvent::Call {
            run_id,
            seq: entry.index,
            name: entry.name.clone(),
            ok: entry.outcome.is_ok(),
            status_code,
        }
    }

    /// The SSE event name.
    pub fn name(&self) -> &'static str {
        match self {
            RunEvent::Call { .. } => "call",
            RunEvent::Child { .. } => "child",
            RunEvent::Output { .. } => "output",
            RunEvent::Done { .. } => "done",
        }
    }
}

/// A run tree's event stream: what happened so far, and the live feed.
pub struct RunEvents {
    inner: Mutex<(Vec<RunEvent>, broadcast::Sender<RunEvent>)>,
}

impl Default for RunEvents {
    fn default() -> Self {
        Self {
            inner: Mutex::new((Vec::new(), broadcast::channel(256).0)),
        }
    }
}

impl RunEvents {
    pub fn publish(&self, event: RunEvent) {
        if let Ok(mut inner) = self.inner.lock() {
            if inner.0.len() < MAX_KEPT_EVENTS {
                inner.0.push(event.clone());
            }
            // No subscriber is no error.
            let _ = inner.1.send(event);
        }
    }

    /// Everything so far plus the live feed after it, taken atomically.
    pub fn subscribe(&self) -> (Vec<RunEvent>, broadcast::Receiver<RunEvent>) {
        match self.inner.lock() {
            Ok(inner) => (inner.0.clone(), inner.1.subscribe()),
            Err(_) => (Vec::new(), broadcast::channel(1).1),
        }
    }
}

struct Entry {
    cancel: watch::Sender<bool>,
    events: Arc<RunEvents>,
}

/// A started run's handle: its id, and its result once it ends.
pub struct RunHandle {
    id: Uuid,
    done: watch::Receiver<Option<RunResult>>,
}

impl RunHandle {
    pub fn id(&self) -> Uuid {
        self.id
    }

    /// The result, once the run ended within `max` (`None`: wait for the end, which the
    /// watchdog bounds). `None` when it is still running after `max`.
    pub async fn wait(&mut self, max: Option<Duration>) -> Option<RunResult> {
        let ended = async {
            loop {
                if let Some(result) = self.done.borrow_and_update().clone() {
                    return Some(result);
                }
                if self.done.changed().await.is_err() {
                    return self.done.borrow().clone();
                }
            }
        };
        match max {
            None => ended.await,
            Some(max) => tokio::time::timeout(max, ended).await.ok().flatten(),
        }
    }
}

#[derive(Default)]
pub struct RunRegistry {
    runs: Mutex<BTreeMap<Uuid, Entry>>,
    /// Sessions whose run lives here: session id → its run's wake-up for new messages.
    sessions: Mutex<BTreeMap<Uuid, Arc<Notify>>>,
}

/// A session run's ear for new messages ([`RunRegistry::listen_session`]).
pub struct SessionListener {
    registry: Arc<RunRegistry>,
    session: Uuid,
    notify: Arc<Notify>,
}

impl SessionListener {
    /// Resolves at the next nudge (or one that came since the last call).
    pub async fn notified(&self) {
        self.notify.notified().await;
    }
}

impl Drop for SessionListener {
    fn drop(&mut self) {
        if let Ok(mut s) = self.registry.sessions.lock()
            && s.get(&self.session)
                .is_some_and(|n| Arc::ptr_eq(n, &self.notify))
        {
            s.remove(&self.session);
        }
    }
}

impl RunRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts `spec` (its row is written before this returns) and runs it in its own task.
    /// [`Self::launch`] from a task of its own — for a run started inside another run's body.
    pub fn launch_detached(
        self: &Arc<Self>,
        exec: Arc<Executor>,
        spec: RunSpec,
    ) -> tokio::task::JoinHandle<Result<RunHandle, ExecutorError>> {
        let registry = Arc::clone(self);
        tokio::spawn(async move { registry.launch(exec, spec).await })
    }

    pub async fn launch(
        self: &Arc<Self>,
        exec: Arc<Executor>,
        spec: RunSpec,
    ) -> Result<RunHandle, ExecutorError> {
        let started = exec.start(&spec).await?;
        Ok(self.launch_started(exec, spec, started))
    }

    /// Runs a run already started ([`Executor::start`]) in its own task — for a caller that
    /// records something about the run before its body begins (a session's continuation).
    pub fn launch_started(
        self: &Arc<Self>,
        exec: Arc<Executor>,
        spec: RunSpec,
        started: super::run::Started,
    ) -> RunHandle {
        let id = started.id;
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let (done_tx, done_rx) = watch::channel(None);
        let events = Arc::new(RunEvents::default());
        if let Ok(mut runs) = self.runs.lock() {
            runs.insert(
                id,
                Entry {
                    cancel: cancel_tx,
                    events: Arc::clone(&events),
                },
            );
        }
        let registry = Arc::clone(self);
        tokio::spawn(async move {
            let result = exec
                .drive(spec, started, cancel_rx, Some(Arc::clone(&events)))
                .await;
            events.publish(RunEvent::Done {
                run_id: id,
                status: result.status,
                outcome: result.outcome,
            });
            let _ = done_tx.send(Some(result));
            if let Ok(mut runs) = registry.runs.lock() {
                runs.remove(&id);
            }
        });
        RunHandle { id, done: done_rx }
    }

    /// Listens for a session's new messages while its run lives here (Fáze 8): [`Self::nudge`]
    /// wakes the returned listener; dropping it stops listening.
    pub fn listen_session(self: &Arc<Self>, session: Uuid) -> SessionListener {
        let notify = Arc::new(Notify::new());
        if let Ok(mut s) = self.sessions.lock() {
            s.insert(session, Arc::clone(&notify));
        }
        SessionListener {
            registry: Arc::clone(self),
            session,
            notify,
        }
    }

    /// A message was queued for `session`: its run, if it lives here, looks at once.
    pub fn nudge(&self, session: Uuid) -> bool {
        let notify = self
            .sessions
            .lock()
            .ok()
            .and_then(|s| s.get(&session).cloned());
        notify.map(|n| n.notify_one()).is_some()
    }

    /// Signals the run `id` (a root) to stop. `false`: it is not running here.
    pub fn cancel(&self, id: Uuid) -> bool {
        match self.runs.lock() {
            Ok(runs) => runs.get(&id).is_some_and(|e| e.cancel.send(true).is_ok()),
            Err(_) => false,
        }
    }

    /// The event stream of a run running here (a root run's id).
    pub fn subscribe(&self, id: Uuid) -> Option<(Vec<RunEvent>, broadcast::Receiver<RunEvent>)> {
        let runs = self.runs.lock().ok()?;
        runs.get(&id).map(|e| e.events.subscribe())
    }

    /// Ids of every run running here.
    pub fn running(&self) -> Vec<Uuid> {
        self.runs
            .lock()
            .map(|r| r.keys().copied().collect())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_late_subscriber_sees_what_happened_before_it() {
        let events = RunEvents::default();
        let id = Uuid::nil();
        events.publish(RunEvent::Child {
            run_id: id,
            parent_run_id: id,
        });
        let (history, mut live) = events.subscribe();
        assert_eq!(history.len(), 1);
        events.publish(RunEvent::Done {
            run_id: id,
            status: RunState::Succeeded,
            outcome: Some(RunOutcome::Ok),
        });
        assert_eq!(live.try_recv().map(|e| e.name()).ok(), Some("done"));
    }
}
