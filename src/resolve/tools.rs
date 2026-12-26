//! Turns the endpoint's items into `tools/list` rows: one [`PlannedTool`] per method of every
//! listed instance and per listed script, its alias applied, its `inputSchema` generated, its
//! budget folded — plus the "one name, one owner" check: two instances offering a method of the
//! same name collide unless one is aliased (design §9). A nested endpoint (roadmap 2d) contributes
//! every tool it has under the name it has there, which an alias here may rename again.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::model::{AliasTarget, Budgets, EndpointDef, Scope, ScriptDef, Slug};
use crate::schema::input_schema;

use super::ResolveError;
use super::plan::{EndpointPlan, PlannedInstance, PlannedTool, ToolTarget};

pub(super) fn build_tools(
    endpoint: &EndpointDef,
    instances: &BTreeMap<Slug, PlannedInstance>,
    exposed: &BTreeSet<Slug>,
    scripts: &BTreeMap<Slug, ScriptDef>,
    nested: &BTreeMap<Slug, Arc<EndpointPlan>>,
    exposed_nested: &BTreeSet<Slug>,
    commands: &BTreeMap<Slug, super::command::PlannedCommand>,
) -> Result<Vec<PlannedTool>, ResolveError> {
    let aliases = &endpoint.aliases;
    let endpoint_budgets = &endpoint.budgets;
    let alias_by_target = reverse_aliases(aliases)?;
    let mut seen_names: BTreeSet<String> = BTreeSet::new();
    let mut tools = Vec::new();
    let mut used_aliases = BTreeSet::new();

    for instance in exposed {
        let Some(planned) = instances.get(instance) else {
            continue;
        };
        for (method, call) in &planned.methods {
            let target = ToolTarget::Method {
                instance: instance.clone(),
                method: method.clone(),
            };
            let name = name_for(
                &alias_by_target,
                &target,
                method.as_str(),
                &mut used_aliases,
            );
            claim_name(&mut seen_names, &name)?;
            tools.push(PlannedTool {
                name,
                input_schema: input_schema(&call.api_call.params),
                target,
                budgets: *endpoint_budgets,
                gate: Default::default(),
            });
        }
    }

    for (slug, script) in scripts {
        let target = ToolTarget::Script(slug.clone());
        let name = name_for(&alias_by_target, &target, slug.as_str(), &mut used_aliases);
        claim_name(&mut seen_names, &name)?;
        tools.push(PlannedTool {
            name,
            input_schema: input_schema(&script.params),
            target,
            budgets: Budgets::fold(*endpoint_budgets, script.budgets),
            gate: Default::default(),
        });
    }

    for (slug, command) in commands {
        let target = ToolTarget::Command(slug.clone());
        let name = name_for(&alias_by_target, &target, slug.as_str(), &mut used_aliases);
        claim_name(&mut seen_names, &name)?;
        tools.push(super::command::tool_of(name, command, *endpoint_budgets));
    }

    for child_slug in exposed_nested {
        let Some(child) = nested.get(child_slug) else {
            continue;
        };
        // R2d/O2: nesting inside the approved space is definer rights; a personal endpoint reaching
        // a space one is checked on its owner's `call` (the gate) every time.
        let crossing = endpoint.scope != Scope::Space && child.scope == Scope::Space;
        for t in &child.tools {
            let target = ToolTarget::Nested {
                endpoint: child_slug.clone(),
                tool: t.name.clone(),
            };
            let name = name_for(&alias_by_target, &target, &t.name, &mut used_aliases);
            claim_name(&mut seen_names, &name)?;
            let mut gate = t.gate.clone();
            if crossing {
                gate.insert(child_slug.clone());
            }
            tools.push(PlannedTool {
                name,
                input_schema: t.input_schema.clone(),
                target,
                budgets: Budgets::fold(*endpoint_budgets, t.budgets),
                gate,
            });
        }
    }

    // An alias over a method the write ceiling filtered out, or over something not listed, is a
    // definition error rather than a silently dead name.
    if let Some(alias) = aliases.keys().find(|a| !used_aliases.contains(*a)) {
        return Err(ResolveError::UnknownAliasTarget {
            alias: alias.clone(),
        });
    }

    // Stable, alphabetical tool order, independent of the order items were visited in.
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(tools)
}

fn name_for(
    alias_by_target: &BTreeMap<ToolTarget, String>,
    target: &ToolTarget,
    default: &str,
    used: &mut BTreeSet<String>,
) -> String {
    match alias_by_target.get(target) {
        Some(alias) => {
            used.insert(alias.clone());
            alias.clone()
        }
        None => default.to_owned(),
    }
}

fn claim_name(seen: &mut BTreeSet<String>, name: &str) -> Result<(), ResolveError> {
    if !seen.insert(name.to_owned()) {
        return Err(ResolveError::DuplicateToolName {
            name: name.to_owned(),
        });
    }
    Ok(())
}

/// Two alias rows naming the same target have no principled winner: a plan failure.
fn reverse_aliases(
    aliases: &BTreeMap<String, AliasTarget>,
) -> Result<BTreeMap<ToolTarget, String>, ResolveError> {
    let mut by_target: BTreeMap<ToolTarget, String> = BTreeMap::new();
    for (alias, target) in aliases {
        let key = match target {
            AliasTarget::Method { instance, method } => ToolTarget::Method {
                instance: instance.clone(),
                method: method.clone(),
            },
            AliasTarget::Script(slug) => ToolTarget::Script(slug.clone()),
            AliasTarget::Command(slug) => ToolTarget::Command(slug.clone()),
            AliasTarget::EndpointTool { endpoint, tool } => ToolTarget::Nested {
                endpoint: endpoint.clone(),
                tool: tool.clone(),
            },
        };
        if let Some(existing) = by_target.insert(key.clone(), alias.clone()) {
            return Err(ResolveError::AmbiguousAlias {
                target: format!("{key:?}"),
                aliases: vec![existing, alias.clone()],
            });
        }
    }
    Ok(by_target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn method(instance: &str, method: &str) -> AliasTarget {
        AliasTarget::Method {
            instance: instance.parse().unwrap(),
            method: method.parse().unwrap(),
        }
    }

    #[test]
    fn reverse_aliases_detects_two_names_for_one_target() {
        let aliases = BTreeMap::from([
            ("first-name".to_owned(), method("crm", "list")),
            ("second-name".to_owned(), method("crm", "list")),
        ]);
        let err = reverse_aliases(&aliases).unwrap_err();
        assert!(matches!(err, ResolveError::AmbiguousAlias { .. }));
    }

    #[test]
    fn reverse_aliases_allows_distinct_targets() {
        let aliases = BTreeMap::from([
            ("a".to_owned(), method("crm", "list")),
            ("b".to_owned(), method("crm-two", "list")),
            ("c".to_owned(), AliasTarget::Script("s".parse().unwrap())),
        ]);
        assert_eq!(reverse_aliases(&aliases).unwrap().len(), 3);
    }

    #[test]
    fn claim_name_rejects_a_repeat() {
        let mut seen = BTreeSet::new();
        claim_name(&mut seen, "foo").unwrap();
        let err = claim_name(&mut seen, "foo").unwrap_err();
        assert!(matches!(err, ResolveError::DuplicateToolName { .. }));
    }
}
