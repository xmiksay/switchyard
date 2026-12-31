//! Every list under the list contract (#64), by its `/api` path, with its spec (issue #80): the
//! one table the contract data (`list_meta`) and facet values (`list_facets::lists`) read.

use super::agent_memory_views::ChangeView;
use super::authorizations::AuthorizationView;
use super::changes::SetView;
use super::dto::{
    AgentView, ApiCallView, CommandView, EndpointView, ScriptView, ServiceView, SkillView,
};
use super::errors_view::{EVENTS_SPEC, StateItem};
use super::external_apps::ExternalAppView;
use super::grants::GrantView;
use super::hooks::HookView;
use super::instances::InstanceView;
use super::list_page::Listed;
use super::list_query::ListSpec;
use super::plugins_views::PluginSummary;
use super::runners::RunnerView;
use super::runs_query;
use super::schedules::ScheduleView;
use super::script_state_views::StateKeyView;
use super::tags::TagView;
use super::tokens::TokenView;
use super::vars::VarView;

/// Every list under the contract, by its `/api` path.
pub(crate) const LISTS: &[(&str, &ListSpec)] = &[
    ("agents", &AgentView::SPEC),
    ("agents/{slug}/memory/changes", &ChangeView::SPEC),
    ("api_calls", &ApiCallView::SPEC),
    ("authorizations", &AuthorizationView::SPEC),
    ("changes", &SetView::SPEC),
    ("commands", &CommandView::SPEC),
    ("endpoints", &EndpointView::SPEC),
    ("errors/events", &EVENTS_SPEC),
    ("errors/state", &StateItem::SPEC),
    ("external_apps", &ExternalAppView::SPEC),
    ("grants", &GrantView::SPEC),
    ("hooks", &HookView::SPEC),
    ("instances", &InstanceView::SPEC),
    ("plugins", &PluginSummary::SPEC),
    ("runners", &RunnerView::SPEC),
    ("runs", &runs_query::SPEC),
    ("schedules", &ScheduleView::SPEC),
    ("scripts", &ScriptView::SPEC),
    ("services", &ServiceView::SPEC),
    ("skills", &SkillView::SPEC),
    ("state", &StateKeyView::SPEC),
    ("tags", &TagView::SPEC),
    ("tokens", &TokenView::SPEC),
    ("vars", &VarView::SPEC),
];
