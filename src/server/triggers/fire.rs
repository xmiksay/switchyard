//! Starting a trigger's run (roadmap Fáze 3, T1), shared by hooks and schedules.
//!
//! | Trigger  | acts as                                             | delegation                 |
//! |----------|-----------------------------------------------------|----------------------------|
//! | space    | `Subject::SpaceTrigger` — no rights, definer rights | none (`no_user_assertion`) |
//! | personal | its owner through the gate (`load_principal`)       | the owner's trigger grant  |
//!
//! Every fire re-checks live — the owner's gate and right to the script (`script.<slug>.call`)
//! and the static check over the live plan — rather than trusting stored `problems`: a trigger
//! broken by its definitions fails that same check (O2), while one refused only by the moment
//! (a revoked trigger grant, a claim lost) fires again once that is fixed (O1). A refusal starts
//! no run and never touches a delegated instance.

use std::sync::Arc;

use serde_json::Value;
use uuid::Uuid;

use crate::authz::{EndpointGrants, Principal};
use crate::credential::{Delegation, GrantKind};
use crate::model::{Scope, Slug, TriggerKind, TriggerTarget};
use crate::runtime::{ExecutorError, RunHandle, RunSpec, TriggerEvent};
use crate::server::principal::{grant_delegation, load_principal};
use crate::server::state::AppState;
use crate::store::{RunCaller, RunCallerKind, RunChannel};
use crate::trigger::{Acting, Unchecked};

/// One firing of a trigger.
pub struct Firing<'a> {
    pub kind: TriggerKind,
    pub trigger_id: Uuid,
    pub slug: &'a Slug,
    pub scope: Scope,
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

/// How the trigger acts right now, or why it may not act at all.
pub async fn acting(
    state: &AppState,
    trigger_id: Uuid,
    scope: &Scope,
) -> Result<(Acting, Delegation), FireError> {
    let stores = state.stores();
    match scope {
        Scope::Space => Ok((
            Acting {
                who: Principal::space_trigger(trigger_id),
                delegation: false,
            },
            Delegation::None,
        )),
        Scope::User(owner) => {
            let who = load_principal(&stores, &state.cfg, *owner, EndpointGrants::All)
                .await
                .map_err(|e| {
                    tracing::error!(error = %e, "trigger: loading the owner failed");
                    FireError::Internal
                })?
                .ok_or_else(|| {
                    FireError::Refused("the owner's account may not act right now".to_owned())
                })?;
            let grant = stores.grant().trigger_of(*owner).await.map_err(|e| {
                tracing::error!(error = %e, "trigger: loading the trigger grant failed");
                FireError::Internal
            })?;
            let delegation = match grant {
                Some(g) => grant_delegation(&stores, g.id, *owner, GrantKind::Trigger)
                    .await
                    .map_err(|e| {
                        tracing::error!(error = %e, "trigger: building the delegation failed");
                        FireError::Internal
                    })?,
                None => Delegation::None,
            };
            let has_grant = !matches!(delegation, Delegation::None);
            Ok((
                Acting {
                    who,
                    delegation: has_grant,
                },
                delegation,
            ))
        }
    }
}

/// Starts the trigger's run, or says why not.
pub async fn fire(state: &AppState, f: Firing<'_>) -> Result<RunHandle, FireError> {
    let (acting, delegation) = acting(state, f.trigger_id, &f.scope).await?;
    let stores = state.stores();
    let plan =
        match crate::trigger::checked_plan(&stores, f.kind, &f.scope, f.target, &f.args, &acting)
            .await
        {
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
            user_id: acting.who.user_id(),
            token_id: None,
        },
        who: acting.who,
        delegation,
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
