//! `GET /api/me` — who the caller is. Trivial, but it is what the admin SPA uses to confirm a
//! session is live and to render the signed-in identity, so it earns its own tiny route.
//!
//! It returns the caller's email/display name and permissions — `roles` and the raw `perms`
//! snapshot — so the SPA can hide what this user may not do. The server still enforces every
//! rule itself (`authz`); this is presentation only.

use axum::Json;
use axum::extract::State;
use serde::Serialize;
use uuid::Uuid;

use crate::authz::Role;
use crate::server::identity::CallerKind;
use crate::server::state::AppState;

use super::{ApiError, Caller};

#[derive(Debug, Serialize)]
pub struct MeView {
    pub id: Uuid,
    pub email: Option<String>,
    pub display_name: Option<String>,
    pub kind: &'static str,
    pub roles: Vec<Role>,
    pub perms: Vec<String>,
    /// `password` (dev login) or `oidc`.
    pub login: &'static str,
    /// May "save and approve" space changes at once (`?apply=true`, Fáze H): an approver or
    /// admin while four eyes are off.
    pub can_apply: bool,
    /// The k8s pool is configured (Fáze 9): a definition's `runner.image` can run.
    pub k8s: bool,
    /// Personal runners are on (`SY_PERSONAL_RUNNERS`): an owner manages — and tags — their own.
    pub personal_runners: bool,
}

fn kind_str(kind: CallerKind) -> &'static str {
    match kind {
        CallerKind::Session => "session",
        CallerKind::Oauth => "oauth",
        CallerKind::IdpToken => "idp_token",
        CallerKind::ServiceToken => "service_token",
        CallerKind::Cli => "cli",
        CallerKind::RunToken => "run_token",
    }
}

pub async fn me(State(state): State<AppState>, caller: Caller) -> Result<Json<MeView>, ApiError> {
    // `Caller`'s extractor resolves only from the session cookie, so `caller.id()` is always a real
    // user row here — but a deleted account mid-session is still reachable, and that is a stale
    // session rather than a server fault.
    let user = state
        .stores()
        .user()
        .get_by_id(caller.id())
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(|| ApiError::NotFound("the signed-in account no longer exists".into()))?;

    let perms = &caller.principal.perms;
    Ok(Json(MeView {
        id: user.id,
        email: user.email,
        display_name: user.display_name,
        kind: kind_str(caller.kind),
        roles: perms.roles().iter().copied().collect(),
        perms: perms.raw().to_vec(),
        login: if user.has_password {
            "password"
        } else {
            "oidc"
        },
        can_apply: crate::authz::can_apply(&caller.principal, state.cfg.approval_four_eyes).is_ok(),
        k8s: state.cfg.runners.k8s.is_some(),
        personal_runners: state.cfg.runners.personal,
    }))
}
