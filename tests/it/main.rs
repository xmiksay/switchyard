//! Every integration test in one binary: linking the crate once instead of once per file.
//! `tests/compile_fail.rs` (trybuild) and `tests/http_upstream.rs` (sets the process-global
//! `HTTP_PROXY`, which would race the rest) stay binaries of their own.

mod agent_support;
mod api_support;
mod command_support;
mod common;
mod delegation_support;
mod draft_support;
mod exec_support;
// Shared with tests/http_upstream.rs: each binary uses a different part of it.
#[path = "mcp_control_plane_support/harness.rs"]
mod cp_harness;
#[allow(dead_code)]
mod fixture;
#[path = "oidc_support/flow.rs"]
mod flow;
#[path = "oidc_support/idp.rs"]
mod idp;
#[path = "oidc_support/idp_grants.rs"]
mod idp_grants;
#[path = "mcp_support/harness.rs"]
mod mcp_harness;
mod nested_support;
#[path = "oauth_support/harness.rs"]
mod oauth_harness;
mod plugin_support;
mod trigger_support;
#[path = "oauth_support/wire.rs"]
mod wire;

mod agent_sessions;
mod agent_sessions_api;
mod agent_sessions_resume;
mod agent_sessions_rights;
mod agent_sessions_script;
mod agent_sessions_store;
mod agents_api;
mod agents_authz;
mod agents_packs;
mod agents_run;
mod agents_run_token;
mod api;
mod api_authorizations;
mod api_base_url_path;
mod api_broken_instances;
mod api_packs;
mod api_script_errors;
mod api_test_run;
mod api_tokens;
mod api_v1;
mod api_write;
mod auth;
mod cli;
mod commands;
mod commands_drafts;
mod commands_exec;
mod commands_exec_setup;
mod commands_hooks;
mod commands_packs;
mod commands_result;
mod credential_path_prefix;
mod delegation;
mod draft_runs;
mod draft_runs_closure;
mod exec_session;
mod grant_refresh;
mod health;
mod hooks_challenge;
mod hooks_dedupe;
mod hooks_dispatch;
mod hooks_intake;
mod hooks_replay;
mod hooks_seen_bodies;
mod http_status;
mod http_upstream_pagination;
mod http_upstream_timeouts;
mod idp_token;
mod k8s_definitions;
mod k8s_rest;
mod label_guard;
mod leader;
mod mcp;
mod mcp_authz;
mod mcp_control_plane;
mod mcp_control_plane_auth;
mod mcp_endpoint_grants;
mod mcp_grant;
mod mcp_grant_expiry;
mod mcp_prompts;
mod mcp_tool_calls;
mod migrations;
mod nested_endpoints;
mod oauth;
mod oauth_flow;
mod oauth_refresh;
mod oidc_login;
mod pack_description;
mod pack_nested;
mod pack_rebind;
mod pack_roundtrip;
mod pack_validate;
mod password_login;
mod plugins_api;
mod plugins_builtin;
mod plugins_cli;
mod plugins_e2e;
mod plugins_install;
mod plugins_uninstall;
mod plugins_update;
mod projection;
mod resolve;
mod resolve_scope;
mod retention;
mod retention_mcp_grant;
mod route_authz;
mod route_table;
mod run_audit_calls;
mod run_audit_detail;
mod run_endpoint_grants;
mod run_lifecycle;
mod run_visibility;
mod runners_e2e;
mod runners_leases;
mod runners_protocol;
mod runtime_budgets;
mod schedules;
mod scope_authz;
mod script;
mod script_agent;
mod script_endpoint;
mod secrets_rotate;
mod shutdown;
mod space_credentials;
mod space_tokens;
mod state_layer;
mod state_store;
mod store;
mod store_api_call_description;
mod store_oidc_identity;
mod store_service_token_endpoints;
mod store_user_delete;
mod trigger_check;
mod versions_api;
mod versions_apply;
mod versions_change_set;
mod versions_slugs;
