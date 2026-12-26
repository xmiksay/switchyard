//! Server-rendered consent screen (`GET`/`POST /oauth/consent`) — one `format!`, no template
//! engine, same reasoning as `server::login`: this flow must work with only a `build.rs`
//! placeholder in `web/dist`.
//!
//! `oauth_consent_requests` carries no `user_id` column (see its migration's doc) — the
//! pending request is keyed only by client/redirect/PKCE/scope, and the row's own id (an
//! unguessable v4 UUID) is what makes the later POST forgery-proof: it must appear in both
//! the link the user clicked and the form body, and is deleted the instant it's consumed
//! either way (approve or deny), so it can never be replayed. The user who is logged in *at
//! POST time* is who the grant is recorded for and who the issued code belongs to.

use axum::Form;
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;
use uuid::Uuid;

use crate::server::identity::SCOPE_MCP;
use crate::server::state::AppState;
use crate::store::ConsentRequest;

use super::authorize::issue_code_and_redirect;
use super::shared::{OAuthError, current_caller, percent_encode};

#[derive(Debug, Deserialize)]
pub struct ConsentQuery {
    pub request_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ConsentForm {
    pub request_id: String,
    pub decision: String,
}

pub async fn get_consent(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ConsentQuery>,
) -> Result<Response, OAuthError> {
    let request_id = parse_request_id(q.request_id.as_deref())?;

    let Some(caller) = current_caller(&state, &headers).await else {
        let next = format!("/oauth/consent?request_id={request_id}");
        return Ok(Redirect::to(&format!("/login?next={}", percent_encode(&next))).into_response());
    };

    let store = state.stores().oauth();
    let req = load_live_request(&store, request_id).await?;
    let client = store
        .get_client(req.client_id)
        .await?
        .ok_or_else(|| OAuthError::bad("invalid_client", "unknown client"))?;
    let downstreams =
        delegated_downstreams(&state, &caller.principal, req.resource.as_deref()).await;

    Ok(Html(render_page(
        request_id,
        &req,
        &client.client_name,
        &downstreams,
    ))
    .into_response())
}

pub async fn post_consent(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<ConsentForm>,
) -> Result<Response, OAuthError> {
    let request_id = parse_request_id(Some(&form.request_id))?;

    let Some(caller) = current_caller(&state, &headers).await else {
        return Err(OAuthError::bad("access_denied", "not logged in"));
    };

    let store = state.stores().oauth();
    let req = load_live_request(&store, request_id).await?;
    if form.decision != "approve" {
        store.delete_consent_request(request_id).await?;
        return Ok(deny_redirect(&req));
    }

    // An OIDC user delegates through an MCP grant of this client: reuse a live one, or run the
    // grant round with the IdP, which consumes the request when it returns (`mcp_grant`).
    let mut grant = None;
    if delegates(&state, &caller).await? {
        grant = state
            .stores()
            .grant()
            .find_mcp(caller.id(), req.client_id)
            .await?;
        if grant.is_none()
            && let Some(oidc_cfg) = &state.cfg.oidc
        {
            let hint = state
                .stores()
                .user()
                .get_by_id(caller.id())
                .await?
                .and_then(|u| u.email);
            let round = crate::server::mcp_grant::McpGrantRound {
                consent_request_id: request_id,
                user_id: caller.id(),
                interactive: false,
            };
            return Ok(
                crate::server::mcp_grant::start(&state, oidc_cfg, round, hint.as_deref()).await,
            );
        }
    }
    // Single-use from here: an approval consumes it, so it can never mint a second code.
    store.delete_consent_request(request_id).await?;

    let scope = req.scope.clone().unwrap_or_else(|| SCOPE_MCP.to_owned());
    store
        .grant_consent(
            caller.id(),
            req.client_id,
            &scope,
            req.resource.as_deref(),
            grant,
        )
        .await?;

    issue_code_and_redirect(
        &state,
        req.client_id,
        caller.id(),
        &req.redirect_uri,
        &req.code_challenge,
        &req.code_challenge_method,
        &scope,
        req.resource.clone(),
        req.state.as_deref(),
        grant,
    )
    .await
}

/// Whether `caller` delegates through an MCP grant: an OIDC account on a server with an OIDC
/// login. A password account (dev/test) or a server without OIDC gets tokens with no grant, so
/// its calls carry no user assertion.
pub(super) async fn delegates(
    state: &AppState,
    caller: &crate::server::identity::Caller,
) -> Result<bool, OAuthError> {
    if state.cfg.oidc.is_none() {
        return Ok(false);
    }
    Ok(state
        .stores()
        .user()
        .get_by_id(caller.id())
        .await?
        .is_some_and(|u| u.oidc_issuer.is_some()))
}

fn parse_request_id(raw: Option<&str>) -> Result<Uuid, OAuthError> {
    raw.and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| OAuthError::bad("invalid_request", "missing or malformed request_id"))
}

/// Loads a pending consent request, treating an already-expired row the same as a missing
/// one (deleting it first so it can't linger and be mistaken for live by a later lookup).
async fn load_live_request(
    store: &crate::store::OauthStore,
    request_id: Uuid,
) -> Result<ConsentRequest, OAuthError> {
    let Some(req) = store.get_consent_request(request_id).await? else {
        return Err(OAuthError::bad(
            "invalid_request",
            "consent request not found or already used",
        ));
    };
    if req.expires_at <= chrono::Utc::now() {
        store.delete_consent_request(request_id).await?;
        return Err(OAuthError::bad(
            "invalid_request",
            "consent request expired",
        ));
    }
    Ok(req)
}

/// The client's redirect for a denied request: `error=access_denied` and its `state`.
pub(crate) fn deny_redirect(req: &ConsentRequest) -> Response {
    let sep = if req.redirect_uri.contains('?') {
        '&'
    } else {
        '?'
    };
    let mut target = format!("{}{sep}error=access_denied", req.redirect_uri);
    if let Some(st) = req.state.as_deref().filter(|s| !s.is_empty()) {
        target.push_str(&format!("&state={}", percent_encode(st)));
    }
    Redirect::to(&target).into_response()
}

/// For a token bound to one endpoint (RFC 8707 `resource` = `/mcp/{slug}`), the instances it
/// lists that act as the caller (delegated authorizations) — what the user lends the client.
/// Only an endpoint `caller` may call is described: anyone else's looks exactly like a missing
/// one, and the token could not reach it anyway.
async fn delegated_downstreams(
    state: &AppState,
    caller: &crate::authz::Principal,
    resource: Option<&str>,
) -> Vec<String> {
    let crate::authz::EndpointGrants::Only(slugs) =
        crate::server::auth::resource_grants(&state.cfg.base_url, resource)
    else {
        return Vec::new();
    };
    let stores = state.stores();
    let mut out = Vec::new();
    for slug in slugs {
        let Ok(Some(scope)) = stores.endpoint().scope_of(&slug).await else {
            continue;
        };
        let endpoint = crate::authz::EndpointRef {
            slug: &slug,
            scope: &scope,
        };
        if crate::authz::check(caller, endpoint, "", crate::authz::Verb::Call).is_err() {
            continue;
        }
        let Ok(Some(endpoint)) = stores.endpoint().get(scope, &slug).await else {
            continue;
        };
        for item in endpoint.items {
            let crate::model::EndpointItem::Instance(instance) = item else {
                continue;
            };
            let Ok(Some(row)) = stores.instance().get_row(scope, &instance).await else {
                continue;
            };
            let Some(auth_id) = row.authorization_id else {
                continue;
            };
            if let Ok(Some(auth)) = stores.authorization().get_by_id(auth_id).await
                && matches!(
                    auth.authorization.kind,
                    crate::model::AuthorizationKind::Delegated(_)
                )
            {
                out.push(format!(
                    "{} ({})",
                    instance.as_str(),
                    row.instance
                        .service_slug
                        .as_ref()
                        .map_or("service deleted", |s| s.as_str())
                ));
            }
        }
    }
    out
}

fn render_page(
    request_id: Uuid,
    req: &ConsentRequest,
    client_name: &str,
    downstreams: &[String],
) -> String {
    let scope = req.scope.as_deref().unwrap_or(SCOPE_MCP);
    // roadmap §4: show where the code goes and what acts as you.
    let host = url::Url::parse(&req.redirect_uri)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_else(|| req.redirect_uri.clone());
    let delegated = if downstreams.is_empty() {
        String::new()
    } else {
        let items: String = downstreams
            .iter()
            .map(|d| format!("<li><code>{}</code></li>", crate::server::html::escape(d)))
            .collect();
        format!("<p class=\"scopes\">It will call these services as you:</p><ul>{items}</ul>")
    };
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Authorize — switchyard</title>
<link rel="stylesheet" href="/static/auth.css">
</head>
<body>
<main>
<h1>Authorize access</h1>
<p class="sub"><strong>{client_name}</strong> wants to call the tools on your endpoints.</p>
<p class="scopes">Requested scope: <code>{scope}</code></p>
<p class="scopes">Returns to: <code>{host}</code></p>
{delegated}
<form method="post" action="/oauth/consent">
  <input type="hidden" name="request_id" value="{request_id}">
  <div class="actions">
    <button type="submit" name="decision" value="approve">Allow</button>
    <button type="submit" name="decision" value="deny" class="secondary">Deny</button>
  </div>
</form>
</main>
</body>
</html>
"#,
        client_name = crate::server::html::escape(client_name),
        scope = crate::server::html::escape(scope),
        host = crate::server::html::escape(&host),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_request_id_rejects_malformed_input() {
        assert!(parse_request_id(Some("not-a-uuid")).is_err());
        assert!(parse_request_id(None).is_err());
    }

    #[test]
    fn parse_request_id_accepts_a_valid_uuid() {
        let id = Uuid::new_v4();
        assert_eq!(parse_request_id(Some(&id.to_string())).unwrap(), id);
    }

    #[test]
    fn render_page_escapes_a_hostile_client_name() {
        let req = ConsentRequest {
            id: Uuid::new_v4(),
            client_id: Uuid::new_v4(),
            redirect_uri: "https://client.example/cb".to_owned(),
            scope: Some("mcp".to_owned()),
            resource: None,
            code_challenge: "abc".to_owned(),
            code_challenge_method: "S256".to_owned(),
            state: None,
            expires_at: chrono::Utc::now(),
        };
        let html = render_page(
            req.id,
            &req,
            "<script>steal()</script>",
            &["crm-obo (crm)".into()],
        );
        assert!(!html.contains("<script>steal()"));
        assert!(html.contains("&lt;script&gt;"));
        assert!(
            html.contains("client.example"),
            "the redirect host is shown"
        );
        assert!(
            html.contains("crm-obo (crm)"),
            "delegated downstreams are shown"
        );
    }
}
