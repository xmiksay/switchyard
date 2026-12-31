//! The Axum server: MCP data plane, OAuth 2.1 AS, read-write admin JSON API, embedded SPA.

pub mod api;
pub mod auth;
pub mod embed;
pub mod error;
pub mod grant;
pub mod health;
mod html;
pub mod identity;
pub mod login;
pub mod login_oidc;
pub mod mcp;
pub mod mcp_grant;
pub mod oauth;
pub mod oidc;
pub mod principal;
pub mod retention;
pub mod router;
mod run_token;
pub mod runners;
pub mod runs_supervisor;
pub mod skill;
pub mod state;
pub mod triggers;

pub use router::build_router;
pub use state::AppState;
