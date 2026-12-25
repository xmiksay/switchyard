//! An agent's run token on a bearer request (roadmap Fáze 7) — split from `auth.rs`.

use crate::authz::EndpointGrants;
use crate::server::auth::{BearerChallenge, ResolvedCredential};
use crate::server::identity::{Caller, CallerKind};
use crate::server::state::AppState;
use crate::store::Stores;

/// A run token: valid only while its agent run is `dispatched`/`running`. A space agent's is
/// exactly its endpoints (definer rights of the approved agent); a personal agent's is its owner
/// — the account gate on every request — narrowed to the agent's endpoints.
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
    let scope = crate::model::Scope::from_owner(run.owner_id);
    let endpoints = match run.agent_slug.parse::<crate::model::Slug>() {
        Ok(slug) => match stores.agent().get(scope, &slug).await {
            Ok(Some(agent)) => agent
                .spec
                .endpoints
                .iter()
                .filter_map(|e| e.parse().ok())
                .collect(),
            _ => return Err(super::auth::challenge(&state.cfg)),
        },
        Err(_) => return Err(super::auth::challenge(&state.cfg)),
    };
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
    caller.agent_run = Some(run.run_id);
    Ok(ResolvedCredential {
        caller,
        control_plane: false,
    })
}
