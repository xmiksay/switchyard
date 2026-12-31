//! The static rules every agent and skill passes on every write (`pack::validate`, so the API,
//! imports and approval alike) — pure, unit-tested. What the plan adds on top (the endpoints'
//! reach, the setup instances' origins) is `resolve::agent`.

use std::collections::{BTreeMap, BTreeSet};

use super::spec::{AgentSpec, SkillSpec};
use crate::command::check::{is_param_name, is_reserved};
use crate::model::{Slug, command_limits as limits};

pub const EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
pub const PERMISSION_MODES: &[&str] = &["default", "acceptEdits", "plan", "bypassPermissions"];
pub const MAX_TOOLS: usize = 100;
/// The hard ceiling of a definition; the operator's `SY_AGENT_MAX_BUDGET_USD` is enforced per run.
pub const PACK_MAX_BUDGET_USD: f64 = 1000.0;
pub const MAX_SUBAGENTS: usize = 20;
pub const MAX_PROMPT_BYTES: usize = 64 * 1024;
pub const MAX_SKILL_BODY_BYTES: usize = 256 * 1024;
pub const MAX_SKILL_FILES: usize = 64;
pub const MAX_SKILL_FILES_BYTES: usize = 1024 * 1024;

/// `{{name}}` placeholders of a template.
pub fn placeholders(template: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else { break };
        out.push(after[..end].trim());
        rest = &after[end + 2..];
    }
    out
}

fn check_tools(what: &str, tools: &[String], endpoints: &BTreeSet<String>) -> Vec<String> {
    let mut errors = Vec::new();
    if tools.len() > MAX_TOOLS {
        errors.push(format!("{what} has more than {MAX_TOOLS} entries"));
    }
    for t in tools {
        if t.is_empty() || t.len() > 256 || t.contains(['\0', '\n', '\r', ',']) {
            errors.push(format!(
                "{what}: {t:?} must be 1-256 characters without NUL, newline or ','"
            ));
        }
        if t.starts_with('-') {
            errors.push(format!(
                "{what}: {t:?} must not start with '-' (it would read as a CLI flag)"
            ));
        }
        if let Some(rest) = t.strip_prefix("mcp__sy-") {
            let endpoint = rest.split("__").next().unwrap_or_default();
            if !endpoints.contains(endpoint) {
                errors.push(format!(
                    "{what}: {t:?} names endpoint {endpoint:?}, which is not in endpoints"
                ));
            }
        }
    }
    errors
}

/// Every static rule of an agent, as messages (empty: valid). `max_budget` is
/// `SY_AGENT_MAX_BUDGET_USD`.
pub fn check_agent(spec: &AgentSpec, max_budget: f64) -> Vec<String> {
    let mut errors = Vec::new();
    if spec.runtime != "claude_code" {
        errors.push(format!(
            "runtime {:?} is not supported (only claude_code)",
            spec.runtime
        ));
    }
    errors.extend(check_mode(spec));
    if spec.model.is_empty() || spec.model.len() > 128 || spec.model.contains(char::is_whitespace) {
        errors.push("model must be 1-128 characters without whitespace".into());
    }
    if let Some(e) = &spec.effort
        && !EFFORTS.contains(&e.as_str())
    {
        errors.push(format!("effort must be one of {EFFORTS:?}"));
    }
    if !(spec.max_budget_usd > 0.0 && spec.max_budget_usd <= max_budget) {
        errors.push(format!(
            "max_budget_usd must be in (0, {max_budget}] (SY_AGENT_MAX_BUDGET_USD)"
        ));
    }
    if let Some(d) = spec.daily_budget_usd
        && !(d.is_finite() && d >= spec.max_budget_usd)
    {
        errors.push("daily_budget_usd must be at least max_budget_usd".into());
    }
    if spec.max_concurrent.is_some_and(|c| !(1..=100).contains(&c)) {
        errors.push("max_concurrent must be between 1 and 100".into());
    }
    if let Some(m) = &spec.memory {
        errors.extend(m.check());
    }
    for (what, text) in [
        (
            "system_prompt",
            spec.system_prompt.as_deref().unwrap_or_default(),
        ),
        ("prompt_template", spec.prompt_template.as_str()),
    ] {
        if text.len() > MAX_PROMPT_BYTES || text.contains('\0') {
            errors.push(format!(
                "{what} must be at most {MAX_PROMPT_BYTES} bytes without NUL"
            ));
        }
    }
    let mut params = BTreeMap::new();
    match spec.params() {
        Ok(ps) => {
            for p in ps {
                let name = p.param.name.clone();
                if !is_param_name(&name) || is_reserved(&name) {
                    errors.push(format!(
                        "param {name:?} must be a non-reserved variable name"
                    ));
                }
                if let Some(pattern) = &p.pattern
                    && regex::Regex::new(pattern).is_err()
                {
                    errors.push(format!("param {name:?}: invalid pattern"));
                }
                if params.insert(name.clone(), p.pattern.is_some()).is_some() {
                    errors.push(format!("param {name:?} is declared twice"));
                }
            }
        }
        Err(e) => errors.push(e),
    }
    errors.extend(crate::model::var::check_names("vars", &spec.vars, &|n| {
        params.contains_key(n)
    }));
    for name in placeholders(&spec.prompt_template) {
        if !params.contains_key(name) {
            errors.push(format!(
                "prompt_template names {{{{{name}}}}}, which is not a param"
            ));
        }
    }
    if !spec.is_session()
        && let Err(e) = crate::schema::output::check(&spec.output_schema)
    {
        errors.push(e);
    }
    for (what, set) in [("endpoints", &spec.endpoints), ("skills", &spec.skills)] {
        for s in set {
            if s.parse::<Slug>().is_err() {
                errors.push(format!("{what}: {s:?} is not a slug"));
            }
        }
    }
    errors.extend(check_tools(
        "allowed_tools",
        &spec.allowed_tools,
        &spec.endpoints,
    ));
    errors.extend(check_tools(
        "disallowed_tools",
        &spec.disallowed_tools,
        &spec.endpoints,
    ));
    if !PERMISSION_MODES.contains(&spec.permission_mode.as_str()) {
        errors.push(format!(
            "permission_mode must be one of {PERMISSION_MODES:?}"
        ));
    }
    if spec.subagents.len() > MAX_SUBAGENTS {
        errors.push(format!("at most {MAX_SUBAGENTS} subagents"));
    }
    for (name, sub) in &spec.subagents {
        if name.parse::<Slug>().is_err() {
            errors.push(format!("subagent {name:?} is not a slug"));
        }
        if spec.skills.contains(name) {
            errors.push(format!("subagent {name:?} has the name of a skill"));
        }
        if sub.description.is_empty() || sub.description.contains('\n') {
            errors.push(format!(
                "subagent {name:?}: description must be one non-empty line"
            ));
        }
        if sub.prompt.len() > MAX_PROMPT_BYTES {
            errors.push(format!("subagent {name:?}: prompt is too long"));
        }
        if let Some(m) = &sub.model
            && (m.is_empty() || m.contains(char::is_whitespace))
        {
            errors.push(format!("subagent {name:?}: model must have no whitespace"));
        }
        errors.extend(check_tools(
            &format!("subagent {name:?} tools"),
            &sub.tools,
            &spec.endpoints,
        ));
    }
    errors.extend(crate::setup::check(&spec.setup, &params));
    errors.extend(
        crate::model::runner::check_labels(&spec.runner.labels)
            .into_iter()
            .chain(crate::model::runner::check_selector_image(
                &spec.runner.labels,
                spec.runner.image.as_deref(),
            ))
            .map(|e| format!("runner: {e}")),
    );
    if !(limits::MIN_DURATION..=limits::MAX_DURATION).contains(&spec.max_duration()) {
        errors.push("max_duration_ms must be between 1000 and 86400000".into());
    }
    if !(limits::MIN_DURATION..=limits::MAX_QUEUE_TTL).contains(&spec.queue_ttl()) {
        errors.push("queue_ttl_ms must be between 1000 and 3600000".into());
    }
    if !(limits::MIN_OUTPUT_BYTES..=limits::MAX_OUTPUT_BYTES).contains(&spec.max_output_bytes) {
        errors.push("max_output_bytes is out of bounds".into());
    }
    errors
}

/// `mode` and what depends on it (Fáze 8): a oneshot has an `output_schema` and no session
/// fields; a session has an idle timeout within its `max_duration`, a bounded workspace lifetime
/// and no `output_schema` of its own (its result is fixed, Rozhodnutí 8/Q2).
fn check_mode(spec: &AgentSpec) -> Vec<String> {
    let mut errors = Vec::new();
    match spec.mode.as_str() {
        "oneshot" => {
            if spec.output_schema.is_null() {
                errors.push("output_schema is required for a oneshot agent".into());
            }
            if spec.idle_timeout_ms.is_some() || spec.workspace_ttl_ms.is_some() {
                errors.push(
                    "idle_timeout_ms and workspace_ttl_ms are for a session agent only".into(),
                );
            }
        }
        "session" => {
            let empty = spec.output_schema.is_null()
                || spec.output_schema.as_object().is_some_and(|o| o.is_empty());
            if !empty {
                errors.push(
                    "a session agent has no output_schema: its result is \
                     {last_text, turns, ended_by, cost_usd}"
                        .into(),
                );
            }
            match spec.idle_timeout_ms {
                None => errors.push("idle_timeout_ms is required for a session agent".into()),
                Some(idle) => {
                    let min = limits::MIN_DURATION.as_millis() as u64;
                    if idle < min || idle > spec.max_duration_ms {
                        errors.push(format!(
                            "idle_timeout_ms must be between {min} and max_duration_ms"
                        ));
                    }
                }
            }
            if let Some(ttl) = spec.workspace_ttl_ms
                && !(limits::MIN_DURATION.as_millis() as u64..=super::spec::MAX_WORKSPACE_TTL_MS)
                    .contains(&ttl)
            {
                errors.push("workspace_ttl_ms must be between 1000 and 604800000 (7 days)".into());
            }
        }
        other => errors.push(format!(
            "mode {other:?} is not supported (oneshot or session)"
        )),
    }
    errors
}

/// A skill file's path: relative, no `..`, not `SKILL.md` itself.
fn check_skill_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 255
        && path != "SKILL.md"
        && !path.starts_with('/')
        && path
            .split('/')
            .all(|p| !p.is_empty() && p != ".." && p != "." && !p.contains('\0'))
}

pub fn check_skill(spec: &SkillSpec) -> Vec<String> {
    let mut errors = Vec::new();
    if spec.description.is_empty()
        || spec.description.len() > 1024
        || spec.description.contains('\n')
    {
        errors.push("description must be one line of 1-1024 characters".into());
    }
    if spec.body.len() > MAX_SKILL_BODY_BYTES || spec.body.contains('\0') {
        errors.push(format!(
            "body must be at most {MAX_SKILL_BODY_BYTES} bytes without NUL"
        ));
    }
    if spec.files.len() > MAX_SKILL_FILES {
        errors.push(format!("at most {MAX_SKILL_FILES} files"));
    }
    if spec.files.values().map(String::len).sum::<usize>() > MAX_SKILL_FILES_BYTES {
        errors.push(format!(
            "files hold more than {MAX_SKILL_FILES_BYTES} bytes"
        ));
    }
    for path in spec.files.keys() {
        if !check_skill_path(path) {
            errors.push(format!(
                "file {path:?} must be a relative path (not SKILL.md)"
            ));
        }
    }
    errors
}

#[cfg(test)]
#[path = "check_tests.rs"]
pub(crate) mod tests;
