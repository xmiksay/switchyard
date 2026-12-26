//! MCP server: two hand-rolled JSON-RPC 2.0 endpoints.
//!
//! **`POST /mcp/{endpoint_slug}`** is the data plane, unchanged from before this module split:
//! the methods of the instances and the scripts one `endpoint` row lists, served as MCP tools
//! to whatever agent consumes them.
//!
//! **Bare `POST /mcp`** is the control plane ([`control`]): the factory an authoring agent
//! (typically Claude Code) talks to in order to define the services/api_calls/scripts/endpoints
//! the data plane then serves. It used to resolve to `cfg.default_endpoint` — an alias for one
//! particular curated endpoint — but a factory's tools must never sit in the context of an agent
//! that only wants to call `get-item` (`plan.md`'s Fáze 5), so it is now its own surface with its
//! own fixed tool set, reachable only by a token minted with `control_plane: true`
//! (`server::auth::ResolvedCredential`, `store::ServiceTokenRecord::control_plane`). See
//! [`control`]'s own module doc for the tool surface, the ownership/ordering rules, and the I5
//! accepted trade-offs specific to letting an agent define arbitrary origins.
//!
//! [`handle`]/[`handle_control_plane`] take raw [`Bytes`], not `Json<T>`: a malformed body must
//! come back as a properly framed JSON-RPC `-32700` ([`rpc::parse_request`]), not axum's
//! bare-text `400` an ordinary extractor would produce on the same input. Authentication also
//! runs *inside* these handlers rather than in a middleware, for the same reason — a missing/bad
//! credential becomes a framed JSON-RPC `401` carrying `WWW-Authenticate`, not axum's plain-text
//! rejection.
//!
//! [`handlers`] owns the data plane's `tools/list`/`tools/call` (the two methods that need a
//! resolved [`crate::resolve::EndpointPlan`]); [`registry`] renders a plan into MCP's
//! tool-descriptor shape; [`invoke`] is the `invoke`/`list_tools` dispatcher; [`rpc`] is the wire
//! format shared by both surfaces; [`instructions`] is the data plane's `initialize` static text.
//!
//! **Endpoint grants.** [`resolve_plan`] is the one place an endpoint slug turns into a
//! plan for every data-plane method that needs one (`initialize`, `tools/list`, `tools/call`), so
//! it is also the one place a service token's endpoint restriction
//! (`server::auth::ResolvedCredential::endpoint_grants`) is enforced — not a per-handler check a
//! later sibling method could forget. A restricted token naming some other slug gets exactly
//! [`build_endpoint_not_found`]'s response: the same shape [`crate::resolve::build_plan`] itself
//! produces for a slug with no row at all. That indistinguishability is the point — a
//! `403`-shaped "exists but you can't reach it" would tell an attacker which slugs to go after.
//! [`resolve_control_plane`] applies the identical reasoning to the `control_plane` capability: a
//! token without it gets [`build_endpoint_not_found`]'s response too, not a distinct "forbidden".

mod control;
mod handlers;
mod instructions;
mod invoke;
mod prompts;
mod registry;
mod rpc;

/// A tool's description as `tools/list` shows it — OpenAPI (`/api/v1`) says the same.
pub(crate) use registry::describe as describe_tool;

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{Value, json};

use crate::authz::{self, EndpointRef, Verb};
use crate::http::redact_message;
use crate::model::Slug;
use crate::resolve::EndpointPlan;
use crate::server::auth::{BearerChallenge, ResolvedCredential, authenticate_bearer};
use crate::server::identity::Caller;
use crate::server::state::AppState;

use instructions::INSTRUCTIONS;
use rpc::{JsonRpcRequest, JsonRpcResponse, parse_request};

const SERVER_NAME: &str = "switchyard";
const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");
const PROTOCOL_VERSION: &str = "2025-03-26";

/// The pseudo-slug bare `/mcp` is treated as, purely for building the identical-to-"unknown
/// endpoint" refusal a `control_plane`-less credential gets (see [`resolve_control_plane`]) —
/// never looked up against `endpoints`, since bare `/mcp` is never resolved as one.
const CONTROL_PLANE_PSEUDO_SLUG: &str = "mcp";

/// Mounts both MCP routes. Generic over `AppState` rather than taking one — nothing in this
/// module needs its own closure state beyond what `AppState` already carries, unlike (say)
/// `chess-base`'s `McpState`, which wraps a static tool registry this crate builds per-request
/// instead (see `registry`'s module doc for why that's cheap here).
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/mcp", post(handle_control_plane))
        .route("/mcp/{endpoint_slug}", post(handle_named))
}

async fn handle_named(
    State(state): State<AppState>,
    Path(endpoint_slug): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    handle(state, endpoint_slug, headers, body).await
}

async fn handle(
    state: AppState,
    endpoint_slug: String,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let credential = match authenticate_bearer(&state, &headers).await {
        Ok(c) => c,
        Err(challenge) => return unauthorized(challenge),
    };

    let req = match parse_request(&body) {
        Ok(req) => req,
        Err(resp) => return (StatusCode::OK, Json(resp)).into_response(),
    };

    if let Some(early) = transport_only(&req) {
        return early;
    }

    let resp = dispatch_method(&state, &endpoint_slug, &credential.caller, req).await;
    (StatusCode::OK, Json(resp)).into_response()
}

/// Bare `POST /mcp` — the control plane. Authentication and JSON-RPC framing mirror [`handle`]
/// exactly (same [`authenticate_bearer`](crate::server::auth::authenticate_bearer), same [`parse_request`], same [`transport_only`]
/// short-circuit); what differs is that there is no endpoint slug to resolve, only the
/// [`resolve_control_plane`] capability check [`control::dispatch_method`] runs internally for
/// its three real methods, the same way [`resolve_plan`] runs internally on the data plane.
async fn handle_control_plane(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let credential = match authenticate_bearer(&state, &headers).await {
        Ok(c) => c,
        Err(challenge) => return unauthorized(challenge),
    };

    let req = match parse_request(&body) {
        Ok(req) => req,
        Err(resp) => return (StatusCode::OK, Json(resp)).into_response(),
    };

    if let Some(early) = transport_only(&req) {
        return early;
    }

    let resp = control::dispatch_method(&state, &credential, req).await;
    (StatusCode::OK, Json(resp)).into_response()
}

/// What both planes answer the same, before any capability check: a notification (no `id`, or
/// any `notifications/*`) gets `202` and no body — JSON-RPC never replies to one, and the MCP
/// HTTP transport says `202` — and `ping` an empty result.
fn transport_only(req: &JsonRpcRequest) -> Option<Response> {
    if req.id.is_none() || req.method.starts_with("notifications/") {
        return Some(StatusCode::ACCEPTED.into_response());
    }
    (req.method == "ping").then(|| {
        let pong = JsonRpcResponse::success(req.id.clone(), serde_json::json!({}));
        (StatusCode::OK, Json(pong)).into_response()
    })
}

async fn dispatch_method(
    state: &AppState,
    endpoint_slug: &str,
    caller: &Caller,
    req: JsonRpcRequest,
) -> JsonRpcResponse {
    match req.method.as_str() {
        "initialize" => match resolve_plan(state, endpoint_slug, caller, &req.id).await {
            Ok(plan) => JsonRpcResponse::success(req.id, initialize_result(&plan)),
            Err(resp) => resp,
        },
        "prompts/list" | "prompts/get" => {
            let plan = match resolve_plan(state, endpoint_slug, caller, &req.id).await {
                Ok(plan) => plan,
                Err(resp) => return resp,
            };
            if req.method == "prompts/list" {
                prompts::list(req.id, &plan)
            } else {
                prompts::get(req.id, &plan, req.params)
            }
        }
        "tools/list" | "tools/call" => {
            // `caller` passed `server::auth::authenticate_bearer` (and the account gate) to
            // get here; whether it may call *this* endpoint — the claims, the endpoint's scope
            // and a service token's endpoint grants — is `authz::check` inside `resolve_plan`,
            // below.
            let plan = match resolve_plan(state, endpoint_slug, caller, &req.id).await {
                Ok(plan) => plan,
                Err(resp) => return resp,
            };
            if req.method == "tools/list" {
                handlers::tools_list(req.id, &plan, caller)
            } else {
                handlers::tools_call(req.id, state, &plan, caller, req.params).await
            }
        }
        other => JsonRpcResponse::error(req.id, -32601, format!("Method not found: {other}")),
    }
}

/// Checks [`ResolvedCredential::control_plane`] for every method that actually does something
/// (`dispatch_method`'s three real arms all funnel through here via [`handle_control_plane`]) —
/// a `Method not found` on an unrelated method never reaches this check, mirroring how
/// [`resolve_plan`]'s own grant check only ever runs for `initialize`/`tools/list`/`tools/call`.
/// A credential lacking the capability gets exactly [`build_endpoint_not_found`]'s response for
/// [`CONTROL_PLANE_PSEUDO_SLUG`] — indistinguishable from a token restricted off some other
/// endpoint, which is indistinguishable from that endpoint never having existed at all. Same
/// reasoning throughout: a capability you lack must never be observable as different from a
/// surface that isn't there.
fn resolve_control_plane(
    credential: &ResolvedCredential,
    id: &Option<Value>,
) -> Result<(), JsonRpcResponse> {
    if credential.control_plane {
        return Ok(());
    }
    Err(JsonRpcResponse::error(
        id.clone(),
        -32001,
        format!("endpoint {CONTROL_PLANE_PSEUDO_SLUG:?} does not exist"),
    ))
}

/// Parses `endpoint_slug`, finds its scope, asks `authz::check(.., Verb::Call)` and resolves the
/// plan through `state.plans` — or builds the JSON-RPC error. A bad slug is `-32602`; a missing
/// endpoint, a token grant miss and a missing permission are all the same `-32001` "does not
/// exist" (design §9): "exists but you may not call it" would tell a caller what to go after.
async fn resolve_plan(
    state: &AppState,
    endpoint_slug: &str,
    caller: &Caller,
    id: &Option<Value>,
) -> Result<Arc<EndpointPlan>, JsonRpcResponse> {
    let slug: Slug = endpoint_slug.parse().map_err(|e| {
        JsonRpcResponse::error(
            id.clone(),
            -32602,
            format!("invalid endpoint {endpoint_slug:?}: {e}"),
        )
    })?;
    let stores = state.stores();
    let scope = match stores.endpoint().scope_of(&slug).await {
        Ok(Some(scope)) => scope,
        Ok(None) => return Err(build_endpoint_not_found(id, &slug)),
        Err(e) => {
            tracing::error!(error = %e, "resolve_plan: endpoint scope lookup failed");
            return Err(JsonRpcResponse::error(id.clone(), -32603, "internal error"));
        }
    };
    let endpoint = EndpointRef {
        slug: &slug,
        scope: &scope,
    };
    if authz::check(&caller.principal, endpoint, "", Verb::Call).is_err() {
        return Err(build_endpoint_not_found(id, &slug));
    }
    state
        .plans
        .get_or_build(&stores, scope, &slug)
        .await
        .map_err(|e| JsonRpcResponse::error(id.clone(), -32001, redact_message(&e.to_string())))
}

/// The same `-32001` shape [`crate::resolve::build_plan`] produces for a slug with no
/// `endpoints` row at all (`ResolveError::EndpointNotFound`'s `Display` text, reproduced here
/// rather than imported since nothing about a grant miss ever reaches `resolve::build_plan` —
/// it is rejected one step earlier, in [`resolve_plan`]).
fn build_endpoint_not_found(id: &Option<Value>, slug: &Slug) -> JsonRpcResponse {
    JsonRpcResponse::error(
        id.clone(),
        -32001,
        redact_message(&format!("endpoint {:?} does not exist", slug.as_str())),
    )
}

/// Builds the `401` response carrying the `WWW-Authenticate` bearer challenge that points an
/// MCP client at `/.well-known/oauth-protected-resource` (served by `server::oauth`).
fn unauthorized(challenge: BearerChallenge) -> Response {
    let body = Json(JsonRpcResponse::error(None, -32000, "Unauthorized"));
    let mut response: Response = (StatusCode::UNAUTHORIZED, body).into_response();
    if let Ok(value) = HeaderValue::from_str(&challenge.www_authenticate) {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, value);
    }
    response
}

/// The generic [`INSTRUCTIONS`] text, plus `plan`'s own human-authored
/// `EndpointPlan::instructions` when the definer set one — the one part of `initialize`'s
/// response that's specific to *this* endpoint rather than to switchyard in general.
fn initialize_result(plan: &EndpointPlan) -> Value {
    let instructions = match &plan.instructions {
        Some(extra) => format!(
            "{INSTRUCTIONS}\n## This endpoint ({})\n\n{extra}\n",
            plan.slug
        ),
        None => INSTRUCTIONS.to_owned(),
    };
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "capabilities": { "tools": {}, "prompts": {} },
        "serverInfo": { "name": SERVER_NAME, "version": SERVER_VERSION },
        "instructions": instructions
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pins the whole point of [`build_endpoint_not_found`]: its message must read exactly
    /// like `resolve::ResolveError::EndpointNotFound`'s own `Display` text, or a restricted
    /// token's rejection becomes distinguishable from a genuinely missing endpoint. Compares
    /// through the serialized wire shape rather than a private field — `JsonRpcResponse`'s
    /// fields are only visible inside `rpc`, its defining module.
    #[test]
    fn endpoint_not_found_message_matches_resolve_errors_own_wording() {
        let slug: Slug = "some-slug".parse().unwrap();
        let resp = build_endpoint_not_found(&Some(json!(1)), &slug);
        let expected = crate::resolve::ResolveError::EndpointNotFound {
            slug: slug.as_str().to_owned(),
        }
        .to_string();
        let wire = serde_json::to_value(&resp).unwrap();
        assert_eq!(wire["error"]["message"], json!(expected));
        assert_eq!(wire["error"]["code"], json!(-32001));
    }

    fn credential(control_plane: bool) -> ResolvedCredential {
        ResolvedCredential {
            caller: Caller::new(
                crate::server::identity::CallerKind::ServiceToken,
                crate::authz::Principal::user(
                    uuid::Uuid::nil(),
                    Default::default(),
                    crate::authz::EndpointGrants::All,
                ),
            ),
            control_plane,
        }
    }

    #[test]
    fn resolve_control_plane_passes_a_capable_credential() {
        assert!(resolve_control_plane(&credential(true), &None).is_ok());
    }

    /// Pins the whole point of [`resolve_control_plane`]: a token lacking the capability gets
    /// exactly what a restricted data-plane token gets for an endpoint outside its grants —
    /// [`build_endpoint_not_found`] for [`CONTROL_PLANE_PSEUDO_SLUG`], never a distinct shape.
    #[test]
    fn resolve_control_plane_refuses_identically_to_an_unknown_endpoint() {
        let err = resolve_control_plane(&credential(false), &Some(json!(1))).unwrap_err();
        let slug: Slug = CONTROL_PLANE_PSEUDO_SLUG.parse().unwrap();
        let expected = build_endpoint_not_found(&Some(json!(1)), &slug);
        assert_eq!(
            serde_json::to_value(&err).unwrap(),
            serde_json::to_value(&expected).unwrap()
        );
    }

    #[test]
    fn unauthorized_response_carries_the_www_authenticate_header() {
        let response = unauthorized(BearerChallenge {
            www_authenticate: r#"Bearer resource_metadata="http://h/.well-known/x""#.to_owned(),
        });
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            response
                .headers()
                .get(header::WWW_AUTHENTICATE)
                .and_then(|v| v.to_str().ok()),
            Some(r#"Bearer resource_metadata="http://h/.well-known/x""#)
        );
    }
}
