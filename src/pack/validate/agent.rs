//! A skill's and an agent's pack checks (Fáze 7): every static rule of `agent::check`, and every
//! skill an agent names travels with it. Its endpoints and its setup instances are checked by the
//! plan (a personal agent may name a space endpoint, like a script's `endpoints`; Fáze 10: a
//! setup instance may be one the space already has, such as a plugin's — `resolve::setup`
//! checks its scope, kind and origin on save, approval and start).

use crate::agent::{AgentSpec, SkillSpec};
use crate::pack::Pack;

use super::ValidationError;

use crate::agent::check::PACK_MAX_BUDGET_USD as MAX_BUDGET_USD;

pub(super) fn validate_skill(errors: &mut Vec<ValidationError>, slug: &str, skill: &SkillSpec) {
    for message in crate::agent::check::check_skill(skill) {
        errors.push(ValidationError::Skill {
            slug: slug.to_owned(),
            message,
        });
    }
}

pub(super) fn validate_agent(
    errors: &mut Vec<ValidationError>,
    pack: &Pack,
    slug: &str,
    agent: &AgentSpec,
) {
    let mut push = |message: String| {
        errors.push(ValidationError::Agent {
            slug: slug.to_owned(),
            message,
        })
    };
    for message in crate::agent::check::check_agent(agent, MAX_BUDGET_USD) {
        push(message);
    }
    for skill in &agent.skills {
        if !pack.skills.contains_key(skill) {
            push(format!("skills names {skill:?}, which is not in this pack"));
        }
    }
}
