//! Starting a trigger's run (roadmap Fáze 3, R3/T1), shared by hooks and schedules. A trigger
//! belongs to the space and acts as `Subject::SpaceTrigger` — no rights, definer rights, no
//! delegation (`no_user_assertion`).
//!
//! Every fire re-checks the static check over the live plan rather than trusting stored
//! `problems`: a trigger broken by its definitions fails that same check (R3/O2) and fires again
//! once a fix is approved. A refusal starts no run and never touches a delegated instance.

use std::sync::Arc;

use serde_json::Value;
use uuid::Uuid;

use crate::authz::Principal;
use crate::credential::Delegation;
use crate::model::{Slug, TriggerKind, TriggerTarget};
use crate::runtime::{ExecutorError, RunHandle, RunSpec, TriggerEvent};
use crate::server::state::AppState;
use crate::store::{RunCaller, RunCallerKind, RunChannel};
use crate::trigger::Unchecked;

/// One firing of a trigger.
pub struct Firing<'a> {
    pub kind: TriggerKind,
    pub trigger_id: Uuid,
    pub slug: &'a Slug,
    pub target: Option<&'a TriggerTarget>,
    pub stored_problems: &'a [String],
    pub args: Value,
    pub event: Value,
    pub event_id: Uuid,
}

#[derive(Debug, thiserror::Error)]
pub enum FireError {
    /// Nothing ran; the reason is recorded with the delivery or firing.
    #[error("{0}")]
    Refused(String),
    #[error("internal error")]
    Internal,
}

/// Starts the trigger's run, or says why not.
pub async fn fire(state: &AppState, f: Firing<'_>) -> Result<RunHandle, FireError> {
    let who = Principal::space_trigger(f.trigger_id);
    let stores = state.stores();
    let plan = match crate::trigger::checked_plan(&stores, f.kind, f.target, &f.args).await {
        Ok(plan) => {
            if !f.stored_problems.is_empty() {
                store_problems(state, f.kind, f.trigger_id, &[]).await;
            }
            plan
        }
        Err(Unchecked::Problems(problems)) => {
            if problems != f.stored_problems {
                store_problems(state, f.kind, f.trigger_id, &problems).await;
            }
            return Err(FireError::Refused(problems.join("; ")));
        }
        Err(Unchecked::Store(e)) => {
            tracing::error!(error = %e, "trigger: planning its script failed");
            return Err(FireError::Internal);
        }
    };
    let (caller_kind, channel) = match f.kind {
        TriggerKind::Hook => (RunCallerKind::Hook, RunChannel::Hook),
        TriggerKind::Schedule => (RunCallerKind::Schedule, RunChannel::Schedule),
    };
    let spec = RunSpec {
        tool: plan.slug.as_str().to_owned(),
        plan: Arc::new(plan),
        args: f.args,
        caller: RunCaller {
            kind: caller_kind,
            id: f.slug.as_str().to_owned(),
            user_id: None,
            token_id: None,
        },
        who,
        delegation: Delegation::None,
        channel,
        parent: None,
        trigger: Some(TriggerEvent {
            id: f.event_id,
            event: Arc::new(f.event),
        }),
    };
    state
        .runs
        .launch(state.executor(), spec)
        .await
        .map_err(|e| match e {
            ExecutorError::ToolNotFound { name } => {
                FireError::Refused(format!("script {name:?} is not on its plan"))
            }
            ExecutorError::Record(e) => {
                tracing::error!(error = %e, "trigger: recording the run failed");
                FireError::Internal
            }
        })
}

/// What the fire-time check found is stored, so the trigger shows broken while it is — and
/// clean again once a fire passes.
async fn store_problems(state: &AppState, kind: TriggerKind, id: Uuid, problems: &[String]) {
    let stores = state.stores();
    let stored = match kind {
        TriggerKind::Hook => stores.hook().set_problems(id, problems).await,
        TriggerKind::Schedule => stores.schedule().set_problems(id, problems).await,
    };
    if let Err(e) = stored {
        tracing::error!(error = %e, "trigger: storing its problems failed");
    }
}
