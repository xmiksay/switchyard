//! The static check against the database: the target script planned as a package, the trigger's
//! right to start it, and — on every approval — every trigger re-checked inside the approval's
//! own transaction, its `problems` stored (Rozhodnutí 3/O2: the approval goes through; a broken
//! trigger is marked, and refused on every fire until a later check clears it).

use std::sync::Arc;

use serde_json::Value;

use crate::authz::{EndpointGrants, Perms, Principal, may_start_script};
use crate::model::{Scope, TriggerKind, TriggerTarget};
use crate::resolve::build_script_plan;
use crate::store::{Conn, StoreError, Stores};

/// Who a trigger acts as for the check, and whether its runs carry a trigger grant.
#[derive(Debug, Clone)]
pub struct Acting {
    pub who: Principal,
    pub delegation: bool,
}

/// Every problem of a trigger of `kind` in `scope` targeting `target`.
pub async fn problems<C: Conn>(
    stores: &Stores<C>,
    kind: TriggerKind,
    scope: &Scope,
    target: Option<&TriggerTarget>,
    args: &Value,
    acting: &Acting,
) -> Vec<String> {
    let Some(target) = target else {
        return vec!["no script is set, or it was deleted".to_owned()];
    };
    if !may_start_script(&acting.who, scope, &target.script, &target.scope) {
        return vec![format!(
            "the owner may not start space script {:?} (it takes script.{}.call)",
            target.script.as_str(),
            target.script.as_str()
        )];
    }
    match build_script_plan(stores, target.scope, &target.script).await {
        Ok(plan) => super::check::check(&plan, kind, args, acting.delegation),
        Err(e) => vec![format!(
            "script {:?} does not plan: {e}",
            target.script.as_str()
        )],
    }
}

/// How the trigger owned by `owner` (`None`: the space) acts, from the database alone (no
/// gate: that is checked on every fire).
async fn acting<C: Conn>(
    stores: &Stores<C>,
    trigger_id: uuid::Uuid,
    scope: &Scope,
) -> Result<Acting, StoreError> {
    match scope {
        Scope::Space => Ok(Acting {
            who: Principal::space_trigger(trigger_id),
            delegation: false,
        }),
        Scope::User(owner) => {
            let (claims, has_grant) = stores.hook().owner_context(*owner).await?;
            Ok(Acting {
                who: Principal::user(*owner, Arc::new(Perms::parse(&claims)), EndpointGrants::All),
                delegation: has_grant,
            })
        }
    }
}

/// Re-checks every hook and schedule over the definitions `stores` sees (an approval's
/// transaction) and stores what changed. Returns how many triggers are broken now.
pub async fn recheck_all<C: Conn>(stores: &Stores<C>) -> Result<usize, StoreError> {
    let mut broken = 0;
    for hook in stores.hook().all().await? {
        let acting = acting(stores, hook.id, &hook.scope).await?;
        let found = problems(
            stores,
            TriggerKind::Hook,
            &hook.scope,
            hook.target.as_ref(),
            &Value::Null,
            &acting,
        )
        .await;
        broken += usize::from(!found.is_empty());
        if found != hook.problems {
            stores.hook().set_problems(hook.id, &found).await?;
        }
    }
    for schedule in stores.schedule().all().await? {
        let acting = acting(stores, schedule.id, &schedule.scope).await?;
        let found = problems(
            stores,
            TriggerKind::Schedule,
            &schedule.scope,
            schedule.target.as_ref(),
            &schedule.args,
            &acting,
        )
        .await;
        broken += usize::from(!found.is_empty());
        if found != schedule.problems {
            stores.schedule().set_problems(schedule.id, &found).await?;
        }
    }
    Ok(broken)
}
