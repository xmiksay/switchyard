//! Turns the endpoint's items into `tools/list` rows: one [`PlannedTool`] per method of every
//! listed instance and per listed script, its alias applied, its `inputSchema` generated, its
//! budget folded — plus the "one name, one owner" check: two instances offering a method of the
//! same name collide unless one is aliased (design §9). A nested endpoint (roadmap 2d) contributes
//! every tool it has at or below this endpoint's write ceiling (issue #52), under the name it has
//! there, which an alias here may rename again.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::model::{Access, AliasTarget, Budgets, EndpointDef, Scope, ScriptDef, Slug};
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
            // Issue #52: the ceiling applies to every tool kind. A nested endpoint contributes a
            // set, like an instance: a tool of it above this ceiling is not a tool here (and an
            // alias over it fails the plan with `UnknownAliasTarget`, as over a method above it).
            if child.target_access(&t.target) > endpoint.write_ceiling {
                continue;
            }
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

impl EndpointPlan {
    /// The declared access of `target` on this plan (issue #52): an api_call's, a script's or a
    /// command's own, a nested tool's as its endpoint plans it, an agent's always `Write`. What
    /// `tools/list` reports as `readOnlyHint` and what a `read` run may dispatch. A target this
    /// plan does not hold is `Write` — the reading that refuses, never the one that allows.
    pub fn target_access(&self, target: &ToolTarget) -> Access {
        let declared = match target {
            ToolTarget::Method { instance, method } => self
                .method(instance, method)
                .map(|(_, m)| m.api_call.access),
            ToolTarget::Script(slug) => self.scripts.get(slug).map(|s| s.access),
            ToolTarget::Command(slug) => self.commands.get(slug).map(|c| c.def.access),
            ToolTarget::Nested { endpoint, tool } => self
                .nested
                .get(endpoint)
                .and_then(|plan| plan.tool(tool).map(|t| plan.target_access(&t.target))),
            ToolTarget::Agent(_) => None,
        };
        declared.unwrap_or(Access::Write)
    }

    /// Whether a run of script `script` on this plan may dispatch only reads (issue #52: its
    /// declared access, rule 3). A script the plan does not hold is read-only — fail closed.
    pub fn script_reads_only(&self, script: &Slug) -> bool {
        self.scripts
            .get(script)
            .is_none_or(|s| s.access == Access::Read)
    }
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

    fn script(slug: &str, access: Access) -> ScriptDef {
        ScriptDef {
            scope: Scope::Space,
            slug: slug.parse().unwrap(),
            source: "1".to_owned(),
            params: vec![],
            instances: BTreeSet::new(),
            endpoints: BTreeSet::new(),
            commands: BTreeSet::new(),
            agents: BTreeSet::new(),
            budgets: Budgets::default(),
            description: None,
            output_schema: serde_json::json!({}),
            access,
        }
    }

    /// Issue #52: a target's access is its own declaration, through nesting; an agent and
    /// anything the plan does not hold read as `Write`.
    #[test]
    fn target_access_follows_the_declaration() {
        let s = |x: &str| -> Slug { x.parse().unwrap() };
        let mut inner = EndpointPlan::for_tests("inner", vec![], vec![script("r", Access::Read)]);
        let mut cmd = crate::command::check::tests::def(&["true"], vec![]);
        cmd.access = Access::Read;
        inner.commands.insert(
            s("c"),
            super::super::command::PlannedCommand {
                def: cmd,
                setup: BTreeMap::new(),
            },
        );
        let mut outer = EndpointPlan::for_tests(
            "outer",
            vec![],
            vec![script("r", Access::Read), script("w", Access::Write)],
        );
        outer.nested.insert(s("inner"), Arc::new(inner));
        let nested = |tool: &str| ToolTarget::Nested {
            endpoint: s("inner"),
            tool: tool.to_owned(),
        };
        for (target, access) in [
            (ToolTarget::Script(s("r")), Access::Read),
            (ToolTarget::Script(s("w")), Access::Write),
            (ToolTarget::Script(s("gone")), Access::Write),
            (ToolTarget::Command(s("c")), Access::Write),
            (nested("r"), Access::Read),
            (nested("gone"), Access::Write),
            (ToolTarget::Agent(s("a")), Access::Write),
        ] {
            assert_eq!(outer.target_access(&target), access, "{target:?}");
        }
        let inner = &outer.nested[&s("inner")];
        assert_eq!(
            inner.target_access(&ToolTarget::Command(s("c"))),
            Access::Read
        );
        assert!(outer.script_reads_only(&s("r")));
        assert!(!outer.script_reads_only(&s("w")));
        assert!(outer.script_reads_only(&s("gone")));
    }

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
