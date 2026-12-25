//! Starting a trigger's run (roadmap Fáze 3, T1), shared by hooks and schedules.
//!
//! | Trigger  | acts as                                             | delegation                 |
//! |----------|-----------------------------------------------------|----------------------------|
//! | space    | `Subject::SpaceTrigger` — no rights, definer rights | none (`no_user_assertion`) |
//! | personal | its owner through the gate (`load_principal`)       | the owner's trigger grant  |
//!
//! Every fire re-checks: stored problems refuse at once (O2); the owner's gate and right to the
//! script (`script.<slug>.call`) and the static check run again over the live plan. A refusal
//! starts no run and never touches a delegated instance.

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
use crate::trigger::Acting;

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
    if !f.stored_problems.is_empty() {
        return Err(FireError::Refused(format!(
            "the trigger is broken: {}",
            f.stored_problems.join("; ")
        )));
    }
    let (acting, delegation) = acting(state, f.trigger_id, &f.scope).await?;
    let stores = state.stores();
    let plan =
        match crate::trigger::checked_plan(&stores, f.kind, &f.scope, f.target, &f.args, &acting)
            .await
        {
            Ok(plan) => plan,
            Err(problems) => {
                mark_broken(state, f.kind, f.trigger_id, &problems).await;
                return Err(FireError::Refused(problems.join("; ")));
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

/// A check that failed at fire time is stored, so the trigger shows broken until a save or an
/// approval clears it (O2) — never a passing gate, which is not a property of the definitions.
async fn mark_broken(state: &AppState, kind: TriggerKind, id: Uuid, problems: &[String]) {
    let stores = state.stores();
    let stored = match kind {
        TriggerKind::Hook => stores.hook().set_problems(id, problems).await,
        TriggerKind::Schedule => stores.schedule().set_problems(id, problems).await,
    };
    if let Err(e) = stored {
        tracing::error!(error = %e, "trigger: storing its problems failed");
    }
}
