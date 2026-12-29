//! `instance.list` / `authorization.list` — read-only metadata (R2b/T12). Which instances exist and
//! over which service and origin, which authorizations exist and of what kind; never a
//! credential, and no tool here can create, change or delete either (I4, I5).

use serde_json::{Value, json};

use crate::model::TagKind;
use crate::server::api::access;
use crate::server::api::object_tags::{Tagged, tag_all};
use crate::server::api::{authorizations, instances};
use crate::server::error::ApiError;
use crate::server::identity::Caller;
use crate::server::state::AppState;

use super::ToolOutcome;
use super::support::outcome_of;

pub(super) fn descriptors() -> Vec<Value> {
    let empty = json!({"type": "object", "properties": {}, "required": []});
    vec![
        json!({
            "name": "instance.list",
            "description": "List the instances you can see: each is a service bound (by a human) \
                to an authorization. Name one in an endpoint's items or a script's instances \
                manifest; its methods are its service's api_calls. Read-only.",
            "inputSchema": empty.clone()
        }),
        json!({
            "name": "authorization.list",
            "description": "List the authorizations you can see — slug, kind (delegated, app, \
                token), status and expiry. Never a credential. Read-only: only a human creates \
                or binds one.",
            "inputSchema": empty
        }),
    ]
}

pub(super) async fn dispatch(state: &AppState, caller: &Caller, name: &str) -> Option<ToolOutcome> {
    Some(match name {
        "instance.list" => outcome_of(list_instances(state, caller).await),
        "authorization.list" => outcome_of(list_authorizations(state, caller).await),
        _ => return None,
    })
}

async fn list_instances(
    state: &AppState,
    caller: &Caller,
) -> Result<Vec<Tagged<instances::InstanceView>>, ApiError> {
    let mut out = Vec::new();
    for scope in access::visible_scopes(state, caller, None).await? {
        let items = state
            .stores()
            .instance()
            .list(scope)
            .await
            .map_err(ApiError::from_store)?;
        out.extend(items.iter().map(instances::to_view));
    }
    tag_all(state, TagKind::Instance, out, |v| v.slug.clone()).await
}

async fn list_authorizations(
    state: &AppState,
    caller: &Caller,
) -> Result<Vec<Tagged<authorizations::AuthorizationView>>, ApiError> {
    let mut out = Vec::new();
    for scope in access::visible_scopes(state, caller, None).await? {
        let items = state
            .stores()
            .authorization()
            .list(scope)
            .await
            .map_err(ApiError::from_store)?;
        out.extend(items.iter().map(authorizations::to_view));
    }
    tag_all(state, TagKind::Authorization, out, |v| v.slug.clone()).await
}
