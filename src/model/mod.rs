//! Domain types. Deliberately free of `sea_orm`: everything here is a plain struct
//! that a unit test can build by hand. [`crate::store`] converts rows into these.
//!
//! Every map/set in this module is `BTreeMap`/`BTreeSet`, never `HashMap`/`HashSet` — iteration
//! order here is observable downstream (generated JSON Schema, fan-out slot assignment).

pub mod agent_session;
mod api_call;
mod authorization;
mod budget;
mod command;
mod endpoint;
pub mod graph;
pub mod memory;
mod origin;
mod param;
mod plugin;
mod projection;
pub mod runner;
mod scope;
mod script;
mod service;
pub mod setup;
mod slug;
mod state;
pub mod string_map;
mod tag;
pub mod trigger;
pub mod var;
mod version;

pub use agent_session::{
    AgentMessage, AgentSession, MessageAuthor, NewSession, Posted, SessionPhase,
};
pub use api_call::{Access, ApiCall, Pagination};
pub use authorization::{
    Authorization, AuthorizationKind, AuthorizationStatus, ClientAuth, CredentialPlacement,
    DelegatedFlow, ExternalApp, Instance, LOGIN_APP,
};
pub use budget::Budgets;
pub use command::{CommandDef, CommandParam, limits as command_limits};
pub use endpoint::{AliasTarget, EndpointDef, EndpointItem};
pub use memory::{
    MAX_ACK_IDS, MemoryAckScope, MemoryAuthor, MemoryChange, MemoryChangeKind, MemoryChangeQuery,
    MemoryConflict, MemoryEdit, MemoryFile, MemoryUnread, MemoryUsage, MemoryView, MemoryWrite,
    MemoryWriteOutcome, index_of,
};
pub use origin::{Origin, OriginError};
pub use param::{
    AllowedHeaderName, HEADER_PARAM_ALLOWLIST, HeaderNameNotAllowed, Param, ParamLocation,
    ParamType, is_header_param_name_allowed,
};
pub use plugin::{PluginRecord, PluginStatus};
pub use projection::{Cardinality, Projection, ProjectionField};
pub use runner::{Runner, RunnerSelector};
pub use scope::{Scope, ScopeKind};
pub use script::ScriptDef;
pub use service::Service;
pub use setup::{CheckoutStep, GitRef, RunStep, SetupStep, StateDecl};
pub use slug::{Slug, SlugError};
pub use state::{
    DRAFT_LAYER_GONE, DRAFT_LAYER_GONE_MESSAGE, DraftLayer, StateChangeOp, StateCompareOutcome,
    StateDeleteOutcome, StateEntry, StateLayer, StateLimits, StateMode, StatePartition, StateRow,
    StateTtl, StateWrite, StateWriteOutcome,
};
pub use tag::{TagColor, TagColorError, TagDef, TagKind, var_key};
pub use trigger::{HookDef, HookLimits, Preset, ScheduleDef, TriggerKind, TriggerTarget, Verify};
pub use var::ScopeVar;
pub use version::{Decision, ObjectKey, ObjectKind, VersionRecord, VersionStatus};
