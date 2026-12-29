//! The declared-access rules a plan enforces statically (issue #52): an item an endpoint lists is
//! declared at or below its write ceiling, and a script declared `read` names nothing that
//! writes — no agent (always a write), no command declared `write`. The runtime refuses the same
//! dispatches again (`runtime::dispatch`, `script_command`, `script_agent`): this only makes a
//! definition that could never run as declared fail on save and approval instead.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::model::{Access, EndpointDef, ScriptDef, Slug};

use super::ResolveError;
use super::plan::{EndpointPlan, ToolTarget};

/// One ceiling rule: a script or command `endpoint` lists must be declared at or below its write
/// ceiling — the item is refused, not silently dropped like a method (or a nested endpoint's
/// tool) above it, because the endpoint names it explicitly.
pub(super) fn check_ceiling(
    endpoint: &EndpointDef,
    kind: &'static str,
    item: &Slug,
    access: Access,
) -> Result<(), ResolveError> {
    if access > endpoint.write_ceiling {
        return Err(ResolveError::AboveCeiling {
            endpoint: endpoint.slug.as_str().to_owned(),
            kind,
            item: item.as_str().to_owned(),
        });
    }
    Ok(())
}

/// A script declared `read` names no agent and no command declared `write` in its manifests.
/// `command_plans` holds every command the scripts name, as packages ([`super::command`]).
pub(super) fn check_read_scripts(
    scripts: &BTreeMap<Slug, ScriptDef>,
    command_plans: &BTreeMap<Slug, Arc<EndpointPlan>>,
) -> Result<(), ResolveError> {
    for (slug, script) in scripts.iter().filter(|(_, s)| s.access == Access::Read) {
        if !script.agents.is_empty() {
            return Err(ResolveError::ReadScriptNamesAgent {
                script: slug.as_str().to_owned(),
            });
        }
        for command in &script.commands {
            let target = ToolTarget::Command(command.clone());
            // A command missing from the plans reads as `Write`: refused, never allowed.
            let access = command_plans
                .get(command)
                .map_or(Access::Write, |p| p.target_access(&target));
            if access == Access::Write {
                return Err(ResolveError::ReadScriptNamesWriteCommand {
                    script: slug.as_str().to_owned(),
                    command: command.as_str().to_owned(),
                });
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::model::{Budgets, Scope};

    fn endpoint(ceiling: Access) -> EndpointDef {
        EndpointDef {
            scope: Scope::Space,
            slug: "ep".parse().unwrap(),
            items: vec![],
            write_ceiling: ceiling,
            budgets: Default::default(),
            instructions: None,
            enabled: true,
            aliases: BTreeMap::new(),
        }
    }

    /// One ceiling rule over every declarable kind — ceiling × access × kind.
    #[test]
    fn an_item_declared_above_the_ceiling_is_refused() {
        let item: Slug = "x".parse().unwrap();
        for kind in ["script", "command"] {
            for (ceiling, access, allowed) in [
                (Access::Read, Access::Read, true),
                (Access::Read, Access::Write, false),
                (Access::Write, Access::Read, true),
                (Access::Write, Access::Write, true),
            ] {
                let result = check_ceiling(&endpoint(ceiling), kind, &item, access);
                assert_eq!(
                    result.is_ok(),
                    allowed,
                    "{kind} {access:?} under {ceiling:?}"
                );
                if let Err(e) = result {
                    assert_eq!(
                        e,
                        ResolveError::AboveCeiling {
                            endpoint: "ep".to_owned(),
                            kind,
                            item: "x".to_owned(),
                        }
                    );
                }
            }
        }
    }

    fn script(access: Access, commands: &[&str], agents: &[&str]) -> ScriptDef {
        let slugs =
            |xs: &[&str]| -> BTreeSet<Slug> { xs.iter().map(|x| x.parse().unwrap()).collect() };
        ScriptDef {
            scope: Scope::Space,
            slug: "s".parse().unwrap(),
            source: "1".to_owned(),
            params: vec![],
            instances: BTreeSet::new(),
            endpoints: BTreeSet::new(),
            commands: slugs(commands),
            agents: slugs(agents),
            budgets: Budgets::default(),
            description: None,
            output_schema: serde_json::json!({}),
            access,
        }
    }

    /// A command's package plan, declared `access`.
    fn command_plan(slug: &str, access: Access) -> Arc<EndpointPlan> {
        let mut def = crate::command::check::tests::def(&["true"], vec![]);
        def.access = access;
        let mut plan = EndpointPlan::for_tests(slug, vec![], vec![]);
        plan.commands.insert(
            slug.parse().unwrap(),
            super::super::command::PlannedCommand {
                def,
                setup: BTreeMap::new(),
            },
        );
        Arc::new(plan)
    }

    /// A `read` script names no agent and no `write` command; a `write` script names anything.
    #[test]
    fn a_read_script_names_nothing_that_writes() {
        let s = |x: &str| -> Slug { x.parse().unwrap() };
        let plans = BTreeMap::from([
            (s("dig"), command_plan("dig", Access::Read)),
            (s("rm"), command_plan("rm", Access::Write)),
        ]);
        let check =
            |script: ScriptDef| check_read_scripts(&BTreeMap::from([(s("s"), script)]), &plans);
        assert_eq!(check(script(Access::Read, &["dig"], &[])), Ok(()));
        assert_eq!(
            check(script(Access::Write, &["rm", "dig"], &["bot"])),
            Ok(())
        );
        assert_eq!(
            check(script(Access::Read, &["dig", "rm"], &[])),
            Err(ResolveError::ReadScriptNamesWriteCommand {
                script: "s".to_owned(),
                command: "rm".to_owned(),
            })
        );
        assert_eq!(
            check(script(Access::Read, &["gone"], &[])),
            Err(ResolveError::ReadScriptNamesWriteCommand {
                script: "s".to_owned(),
                command: "gone".to_owned(),
            })
        );
        assert_eq!(
            check(script(Access::Read, &[], &["bot"])),
            Err(ResolveError::ReadScriptNamesAgent {
                script: "s".to_owned()
            })
        );
    }
}
