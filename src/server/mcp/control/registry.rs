//! `tools/list`'s full payload for the control plane: every resource module's own
//! [`descriptors`]-named function, concatenated. Unlike [`super::super::registry`] (the data
//! plane's tool renderer), there is no per-request plan here to render — the control plane's
//! tool set is fixed, so this list is the same for every call.

use serde_json::Value;

use super::{
    agent_memory, agents, api_calls, commands, endpoints, facets, instances, runs, script_state,
    scripts, services, skills, tags, vars,
};

pub(super) fn descriptors() -> Vec<Value> {
    let mut tools = Vec::new();
    tools.extend(services::descriptors());
    tools.extend(api_calls::descriptors());
    tools.extend(scripts::descriptors());
    tools.extend(commands::descriptors());
    tools.extend(skills::descriptors());
    tools.extend(agents::descriptors());
    tools.extend(agent_memory::descriptors());
    tools.extend(vars::descriptors());
    tools.extend(endpoints::descriptors());
    tools.extend(instances::descriptors());
    tools.extend(runs::descriptors());
    tools.extend(facets::descriptors());
    tools.extend(tags::descriptors());
    tools.extend(script_state::descriptors());
    tools
}
