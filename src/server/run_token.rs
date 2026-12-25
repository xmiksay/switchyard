//! An agent's run token on a bearer request (roadmap Fáze 7) — split from `auth.rs`.

use crate::authz::EndpointGrants;
use crate::server::auth::{BearerChallenge, ResolvedCredential};
use crate::server::identity::{AgentRun, Caller, CallerKind};
use crate::server::state::AppState;
use crate::store::Stores;

/// A run token: valid only while its agent run is `dispatched`/`running`. A space agent's is
/// exactly the endpoints its run was planned with (definer rights); a personal agent's is its
/// owner — the account gate on every request — narrowed to those endpoints.
pub(super) async fn resolve(
    state: &AppState,
    stores: &Stores,
    token: &str,
) -> Result<ResolvedCredential, BearerChallenge> {
    let hash = crate::store::sha256_hex(token.as_bytes());
    let run = match stores.run().resolve_run_token(&hash).await {
        Ok(Some(run)) => run,
        Ok(None) => return Err(super::auth::challenge(&state.cfg)),
        Err(e) => {
            tracing::error!(error = %e, "authenticate_bearer: run token lookup failed");
            return Err(super::auth::challenge(&state.cfg));
        }
    };
    // The run's own reach, as planned — never the live agent's (a draft has none; an edit
    // mid-run must not widen or narrow a token already handed out).
    let endpoints = run
        .endpoints
        .iter()
        .filter_map(|e| e.parse().ok())
        .collect();
    let principal = match run.owner_id {
        None => crate::authz::Principal::run_token(run.run_id, endpoints),
        Some(owner) => {
            match super::auth::principal(stores, &state.cfg, owner, EndpointGrants::Only(endpoints))
                .await
            {
                Some(p) => p,
                None => return Err(super::auth::challenge(&state.cfg)),
            }
        }
    };
    let mut caller = Caller::new(CallerKind::RunToken, principal);
    caller.agent_run = Some(AgentRun {
        id: run.run_id,
        deadline_at: run.deadline_at,
    });
    Ok(ResolvedCredential {
        caller,
        control_plane: false,
    })
}
