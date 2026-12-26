//! Caller identity: who is making a request ([`CallerKind`]) and what they may do
//! ([`Principal`], decided by `crate::authz`).
//!
//! **The session cookie reaches only `/api/*`** (design §2). [`Caller`]'s `FromRequestParts`
//! resolves exclusively from the cookie and never inspects `Authorization`, so a bearer token
//! cannot construct a `Caller` this way at all; `/mcp*` and `/api/v1/*` authenticate bearer-only
//! (`server::auth::authenticate_bearer`) and never read the cookie. The extractor also refuses
//! anything under `/api/v1`, as defence in depth should a route there ever use it by mistake.
//!
//! Every path to a `Caller` goes through `server::principal::load_principal`, the one place that
//! checks `disabled_at`, the `member` claim and the permission snapshot's TTL.
//!
//! [`SCOPE_MCP`] is `server::oauth`'s one OAuth *scope* string — an unrelated meaning of
//! "scope" from `model::Scope`.

use axum::extract::{FromRequestParts, OriginalUri};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use uuid::Uuid;

use crate::authz::Principal;
use crate::credential::Delegation;
use crate::model::Scope;
use crate::store::{RunCaller, RunCallerKind};

use super::auth;
use super::state::AppState;

/// `server::oauth`'s one supported/default OAuth scope string — see this module's own doc for
/// why it lives here despite no longer describing anything about `Caller`.
pub const SCOPE_MCP: &str = "mcp";

/// How a [`Caller`] was resolved. Never affects *what* a caller may do beyond the
/// `ServiceToken`-is-mcp-only split described in this module's own doc — the audit log
/// (`runs.caller_kind`) wants that distinct from the caller id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallerKind {
    /// A server-rendered browser session (the `/login` cookie).
    Session,
    /// A minted, hashed-at-rest bearer token (`switchyard token mint`).
    ServiceToken,
    /// An OAuth 2.1 access token (`server::oauth`'s own token endpoint). Deliberately its own
    /// variant, not folded into `Session`: `server::auth::authenticate_bearer`'s OAuth branch
    /// resolves to the same granting user a browser session would, but the audit log
    /// (`runs.caller_kind`) wants to say *how* the caller showed up, and "presented a bearer
    /// OAuth token over `/mcp`" is not "presented a cookie in a browser" even when both name the
    /// same person.
    Oauth,
    /// A raw access token of the login IdP presented on `/mcp` (2b): permissions come from the
    /// token's own claim, the snapshot is never rewritten, and there is no control plane (R2b/T8).
    IdpToken,
    /// The trusted local operator running the `switchyard` binary directly. Never reachable
    /// from a network request — there is no transport that produces this variant.
    Cli,
    /// An agent's run token (`sy_run_…`, Fáze 7): only `/mcp/{endpoint}` of the agent's
    /// endpoints, only while its run is `dispatched`/`running`.
    RunToken,
}

/// How a run's `caller_kind` column should read for a given [`CallerKind`] — the one place this
/// mapping is written down, so the four `runtime::recorder`/CLI/MCP call sites that used to
/// hardcode a `RunCallerKind` literal can't drift from each other or from `CallerKind` again.
impl From<CallerKind> for RunCallerKind {
    fn from(kind: CallerKind) -> Self {
        match kind {
            CallerKind::Session => RunCallerKind::Session,
            CallerKind::ServiceToken => RunCallerKind::ServiceToken,
            CallerKind::Oauth => RunCallerKind::Oauth,
            CallerKind::IdpToken => RunCallerKind::IdpToken,
            CallerKind::Cli => RunCallerKind::Cli,
            CallerKind::RunToken => RunCallerKind::RunToken,
        }
    }
}

/// An authenticated caller: how they showed up ([`CallerKind`], for the audit log), what they
/// may do ([`Principal`], for `authz`) and whose identity a delegated instance acts as
/// ([`Delegation`] — their session or MCP grant, or the raw IdP token they presented; never
/// anyone else's).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    pub kind: CallerKind,
    pub principal: Principal,
    pub delegation: Delegation,
    /// The agent run whose run token this is (Fáze 7): a tool call is a child of that run.
    pub agent_run: Option<AgentRun>,
    /// The session asked `?apply=true` ("save and approve", Fáze H): a space write proposes and
    /// approves at once (`api::drafts::propose`). Only the session extractor sets it, so the MCP
    /// control plane, the CLI and plugins only ever propose.
    pub apply: bool,
}

/// The agent run behind a run token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentRun {
    pub id: Uuid,
    /// The agent run's own deadline: a tool call it makes never outlives it.
    pub deadline_at: chrono::DateTime<chrono::Utc>,
}

impl Caller {
    /// A caller without a delegation (a service token, a password user).
    pub fn new(kind: CallerKind, principal: Principal) -> Self {
        Self {
            kind,
            principal,
            delegation: Delegation::None,
            agent_run: None,
            apply: false,
        }
    }

    pub fn with_delegation(mut self, delegation: Delegation) -> Self {
        self.delegation = delegation;
        self
    }

    /// The trusted local operator. A process that can run `switchyard` at all already holds the
    /// database and every key, so gating it further would be theatre.
    pub fn cli() -> Self {
        Self {
            kind: CallerKind::Cli,
            principal: Principal::cli(),
            delegation: Delegation::None,
            agent_run: None,
            apply: false,
        }
    }

    /// The user behind the caller; the nil uuid for the CLI.
    pub fn id(&self) -> Uuid {
        self.principal.user_id().unwrap_or_default()
    }

    /// The caller's personal scope. The CLI has none and gets the space.
    pub fn personal_scope(&self) -> Scope {
        self.principal.personal_scope().unwrap_or(Scope::Space)
    }

    /// How a run started by this caller is recorded.
    pub fn run_caller(&self) -> RunCaller {
        RunCaller {
            kind: RunCallerKind::from(self.kind),
            id: match (self.agent_run, self.principal.space_token_id()) {
                (Some(run), _) => run.id.to_string(),
                (None, Some(token)) => format!("space-token:{token}"),
                (None, None) => self.id().to_string(),
            },
            user_id: self.principal.user_id(),
            token_id: self.principal.space_token_id(),
        }
    }
}

impl FromRequestParts<AppState> for Caller {
    type Rejection = (StatusCode, &'static str);

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let path = parts
            .extensions
            .get::<OriginalUri>()
            .map_or_else(|| parts.uri.path(), |u| u.0.path());
        if path == "/api/v1" || path.starts_with("/api/v1/") {
            return Err((
                StatusCode::UNAUTHORIZED,
                "session cookies are not accepted here",
            ));
        }
        let session_token = parts
            .headers
            .get(header::COOKIE)
            .and_then(|v| v.to_str().ok())
            .and_then(|h| auth::cookie_value(h, auth::SESSION_COOKIE_NAME));
        let Some(token) = session_token else {
            return Err((StatusCode::UNAUTHORIZED, "no session cookie"));
        };
        let apply = parts.uri.query().is_some_and(|q| {
            url::form_urlencoded::parse(q.as_bytes()).any(|(k, v)| k == "apply" && v == "true")
        });
        match auth::resolve_session(state, token).await {
            Ok(Some(caller)) => Ok(Caller { apply, ..caller }),
            Ok(None) => Err((StatusCode::UNAUTHORIZED, "invalid or expired session")),
            Err(e) => {
                tracing::error!(error = %e, "Caller extractor: session lookup failed");
                Err((StatusCode::INTERNAL_SERVER_ERROR, "session lookup failed"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_caller_is_its_own_kind_with_the_nil_id() {
        let caller = Caller::cli();
        assert_eq!(caller.kind, CallerKind::Cli);
        assert_eq!(caller.id(), Uuid::nil());
        assert_eq!(caller.run_caller().user_id, None);
    }

    #[test]
    fn a_user_caller_records_its_user_as_initiator() {
        let id = Uuid::new_v4();
        let caller = Caller::new(
            CallerKind::Oauth,
            Principal::user(id, Default::default(), crate::authz::EndpointGrants::All),
        );
        assert_eq!(caller.id(), id);
        assert_eq!(caller.personal_scope(), Scope::User(id));
        let run = caller.run_caller();
        assert_eq!(run.user_id, Some(id));
        assert_eq!(run.kind, RunCallerKind::Oauth);
        assert_eq!(run.id, id.to_string());
    }

    #[test]
    fn every_caller_kind_maps_to_a_distinct_run_caller_kind() {
        let mapped = [
            RunCallerKind::from(CallerKind::Session),
            RunCallerKind::from(CallerKind::ServiceToken),
            RunCallerKind::from(CallerKind::Oauth),
            RunCallerKind::from(CallerKind::IdpToken),
            RunCallerKind::from(CallerKind::Cli),
        ];
        for i in 0..mapped.len() {
            for j in (i + 1)..mapped.len() {
                assert_ne!(mapped[i], mapped[j]);
            }
        }
    }
}
