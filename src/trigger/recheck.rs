//! The static check against the database: the target script planned as a package and — on every
//! approval — every trigger re-checked inside the approval's own transaction, its `problems`
//! stored (Rozhodnutí 3/O2: the approval goes through; a broken trigger is marked, and refused on
//! every fire until a later check clears it). A trigger belongs to the space and acts as itself
//! (`Principal::space_trigger`), so nothing about a person is checked.

use serde_json::Value;

use crate::model::{Scope, TriggerKind, TriggerTarget};
use crate::resolve::{EndpointPlan, ResolveError, build_script_plan};
use crate::store::{Conn, StoreError, Stores};

/// Why a trigger's check did not produce a plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unchecked {
    /// The trigger may not fire as things stand.
    Problems(Vec<String>),
    /// Reading the definitions failed — says nothing about the trigger, so it is never stored
    /// as a problem at fire time (and its text never reaches a reader of the trigger).
    Store(String),
}

/// Every problem of a trigger of `kind` targeting `target`. A failed read is an error, never a
/// problem: it says nothing about the trigger and must not be stored or shown as one.
pub async fn problems<C: Conn>(
    stores: &Stores<C>,
    kind: TriggerKind,
    target: Option<&TriggerTarget>,
    args: &Value,
) -> Result<Vec<String>, StoreError> {
    match checked_plan(stores, kind, target, args).await {
        Ok(_) => Ok(Vec::new()),
        Err(Unchecked::Problems(problems)) => Ok(problems),
        Err(Unchecked::Store(e)) => Err(StoreError::Internal(e)),
    }
}

/// The target's package plan, if the trigger checks; else its problems.
pub async fn checked_plan<C: Conn>(
    stores: &Stores<C>,
    kind: TriggerKind,
    target: Option<&TriggerTarget>,
    args: &Value,
) -> Result<EndpointPlan, Unchecked> {
    let Some(target) = target else {
        return Err(Unchecked::Problems(vec![
            "no script is set, or it was deleted".to_owned(),
        ]));
    };
    let plan = build_script_plan(stores, Scope::Space, &target.script)
        .await
        .map_err(|e| {
            let msg = format!("script {:?} does not plan: {e}", target.script.as_str());
            match e {
                ResolveError::Store(_) => Unchecked::Store(msg),
                _ => Unchecked::Problems(vec![msg]),
            }
        })?;
    let problems = super::check::check(&plan, kind, args);
    if problems.is_empty() {
        Ok(plan)
    } else {
        Err(Unchecked::Problems(problems))
    }
}

/// Re-checks every hook and schedule over the definitions `stores` sees (an approval's
/// transaction) and stores what changed. Returns how many triggers are broken now.
pub async fn recheck_all<C: Conn>(stores: &Stores<C>) -> Result<usize, StoreError> {
    let mut broken = 0;
    for hook in stores.hook().all().await? {
        let found = problems(
            stores,
            TriggerKind::Hook,
            hook.target.as_ref(),
            &Value::Null,
        )
        .await?;
        broken += usize::from(!found.is_empty());
        if found != hook.problems {
            stores.hook().set_problems(hook.id, &found).await?;
        }
    }
    for schedule in stores.schedule().all().await? {
        let found = problems(
            stores,
            TriggerKind::Schedule,
            schedule.target.as_ref(),
            &schedule.args,
        )
        .await?;
        broken += usize::from(!found.is_empty());
        if found != schedule.problems {
            stores.schedule().set_problems(schedule.id, &found).await?;
        }
    }
    Ok(broken)
}
