//! Claims on the MCP data plane and control plane, and the cookie/bearer split (roadmap 2a, design
//! §2): a space endpoint takes `admin`, `approver` or `endpoint.<slug>.call`; a personal one only
//! its owner; a refusal looks exactly like a missing endpoint; the session cookie never works on
//! `/mcp*` or `/api/v1/*`. Skipped without `TEST_DATABASE_URL`.

mod api_support;
mod common;
mod fixture;

use anyhow::Result;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use api_support::{Harness, admin, approve_all, as_cookie, setup};
use switchyard::model::Scope;

async fn raw(
    h: &Harness,
    method: Method,
    path: &str,
    cookie: Option<&str>,
    bearer: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Value) {
    let mut b = Request::builder().method(method).uri(path);
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    if let Some(t) = bearer {
        b = b.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let body = match body {
        Some(v) => {
            b = b.header(header::CONTENT_TYPE, "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let resp = h
        .router
        .clone()
        .oneshot(b.body(body).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        headers,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn token_for(h: &Harness, perms: &[&str], control_plane: bool) -> Result<(Uuid, String)> {
    let user = h.db.create_user_with(perms).await?;
    let minted = h
        .stores
        .service_token()
        .mint(user, "t".into(), None, Default::default(), control_plane)
        .await?;
    Ok((user, minted.plaintext))
}

async fn tools_list(h: &Harness, token: &str, slug: &str) -> Value {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
    raw(
        h,
        Method::POST,
        &format!("/mcp/{slug}"),
        None,
        Some(token),
        Some(body),
    )
    .await
    .2
}

fn not_found(resp: &Value, slug: &str) -> bool {
    resp["error"]["code"] == json!(-32001)
        && resp["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains(&format!("{slug:?}")) && m.contains("does not exist"))
}

fn endpoint(slug: &str, scope: &str) -> Value {
    json!({"slug": slug, "scope": scope, "items": []})
}

#[tokio::test]
async fn space_endpoint_call_matrix() -> Result<()> {
    let Some(h) = setup().await? else {
        return Ok(());
    };
    let (status, _) = admin(
        &h,
        Method::POST,
        "/api/endpoints",
        Some(endpoint("crm", "space")),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    approve_all(&h).await;
    let cases: &[(&[&str], bool)] = &[
        (&["member"], false),
        (&["member", "editor"], false),
        (&["member", "endpoint.crm.review"], false),
        (&["member", "endpoint.other.call"], false),
        (&["member", "Endpoint.crm.call"], false),
        (&["member", "endpoint.crm.call"], true),
        (&["member", "approver"], true),
        (&["member", "admin"], true),
    ];
    for (perms, allowed) in cases {
        let (_, token) = token_for(&h, perms, false).await?;
        let resp = tools_list(&h, &token, "crm").await;
        if *allowed {
            assert!(resp["result"]["tools"].is_array(), "{perms:?}: {resp}");
        } else {
            assert!(not_found(&resp, "crm"), "{perms:?}: {resp}");
        }
    }
    h.db.teardown().await
}

#[tokio::test]
async fn a_personal_endpoint_answers_only_its_owner() -> Result<()> {
    let Some(h) = setup().await? else {
        return Ok(());
    };
    let (alice, alice_token) = token_for(&h, &["member"], false).await?;
    let alice_cookie = h.db.session_cookie(alice).await?;
    let (status, _) = as_cookie(
        &h,
        &alice_cookie,
        Method::POST,
        "/api/endpoints",
        Some(endpoint("alice-ep", "personal")),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert!(tools_list(&h, &alice_token, "alice-ep").await["result"]["tools"].is_array());

    let everything = [
        "member",
        "admin",
        "approver",
        "editor",
        "endpoint.alice-ep.call",
    ];
    let (_, bob_token) = token_for(&h, &everything, false).await?;
    let refused = tools_list(&h, &bob_token, "alice-ep").await;
    let missing = tools_list(&h, &bob_token, "no-such-ep").await;
    assert!(not_found(&refused, "alice-ep"), "{refused}");
    assert_eq!(refused["error"]["code"], missing["error"]["code"]);
    h.db.teardown().await
}

/// design §2: the cookie is for the SPA's `/api/*`; `/mcp*` and `/api/v1/*` are bearer-only.
#[tokio::test]
async fn the_session_cookie_is_refused_on_mcp_and_api_v1() -> Result<()> {
    let Some(h) = setup().await? else {
        return Ok(());
    };
    let rpc = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
    for path in ["/mcp", "/mcp/anything"] {
        let (status, headers, _) = raw(
            &h,
            Method::POST,
            path,
            Some(&h.admin_cookie),
            None,
            Some(rpc.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
        assert!(headers.contains_key(header::WWW_AUTHENTICATE), "{path}");
    }
    for path in ["/api/v1/foo", "/api/v1/crm/tool"] {
        let (status, headers, _) =
            raw(&h, Method::GET, path, Some(&h.admin_cookie), None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
        assert!(headers.contains_key(header::WWW_AUTHENTICATE), "{path}");
    }
    let (_, token) = token_for(&h, &["member"], false).await?;
    let (status, _, _) = raw(&h, Method::GET, "/api/v1/foo", None, Some(&token), None).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a bearer gets past auth; no routes until 2d"
    );
    // ... and a bearer still never reaches the admin API.
    let (status, _, _) = raw(&h, Method::GET, "/api/me", None, Some(&token), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    h.db.teardown().await
}

/// The control plane writes the caller's personal space; `scope: space` for an editor or admin,
/// and then only as a draft (roadmap 2c; the 2a/O6 admin-only transition is over).
#[tokio::test]
async fn the_control_plane_drafts_the_space_for_an_editor_or_admin() -> Result<()> {
    let Some(h) = setup().await? else {
        return Ok(());
    };
    let create = |slug: &str, scope: &str| {
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
            "name": "endpoint.create",
            "arguments": {"slug": slug, "scope": scope, "items": []}
        }})
    };
    let (_, member) = token_for(&h, &["member"], true).await?;
    let (_, _, resp) = raw(
        &h,
        Method::POST,
        "/mcp",
        None,
        Some(&member),
        Some(create("m-ep", "space")),
    )
    .await;
    assert_eq!(resp["result"]["isError"], json!(true), "{resp}");
    let (_, _, resp) = raw(
        &h,
        Method::POST,
        "/mcp",
        None,
        Some(&member),
        Some(create("m-ep", "personal")),
    )
    .await;
    assert!(resp["result"]["isError"].is_null(), "{resp}");

    for (perms, slug) in [
        (&["member", "editor"][..], "e-ep"),
        (&["member", "admin"], "a-ep"),
    ] {
        let (_, token) = token_for(&h, perms, true).await?;
        let (_, _, resp) = raw(
            &h,
            Method::POST,
            "/mcp",
            None,
            Some(&token),
            Some(create(slug, "space")),
        )
        .await;
        assert!(resp["result"]["isError"].is_null(), "{resp}");
        assert!(resp.to_string().contains("pending"), "a draft: {resp}");
        let live = h.stores.endpoint().scope_of(&slug.parse()?).await?;
        assert_eq!(live, None, "nothing live before approval");
    }
    approve_all(&h).await;
    let scope = h.stores.endpoint().scope_of(&"a-ep".parse()?).await?;
    assert_eq!(scope, Some(Scope::Space));
    h.db.teardown().await
}

/// roadmap 2a `user disable`: an OAuth access token stops working on `/mcp` the moment its user is
/// disabled (the gate), and `disable`'s revocation deletes it for good.
#[tokio::test]
async fn a_disabled_users_oauth_token_is_refused_on_mcp() -> Result<()> {
    let Some(h) = setup().await? else {
        return Ok(());
    };
    let user = h.db.create_user_with(&["member"]).await?;
    let (client, _) = h
        .stores
        .oauth()
        .register_client(
            switchyard::store::NewOauthClient {
                client_name: "c".into(),
                redirect_uris: vec!["http://client.example/cb".into()],
                grant_types: vec!["authorization_code".into()],
                token_endpoint_auth_method: "none".into(),
                scope: None,
            },
            false,
        )
        .await?;
    let issued = h
        .stores
        .oauth()
        .issue_token(
            switchyard::store::TokenGrant {
                grant_id: None,
                client_id: client.id,
                user_id: user,
                scope: Some("mcp".into()),
                resource: None,
            },
            std::time::Duration::from_secs(300),
            None,
        )
        .await?;
    let initialize = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize"});
    let (status, _, _) = raw(
        &h,
        Method::POST,
        "/mcp",
        None,
        Some(&issued.access_token),
        Some(initialize.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    h.stores.user().set_disabled(user, true).await?;
    let (status, headers, _) = raw(
        &h,
        Method::POST,
        "/mcp",
        None,
        Some(&issued.access_token),
        Some(initialize.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(headers.contains_key(header::WWW_AUTHENTICATE));

    assert_eq!(h.stores.oauth().delete_all_for_user(user).await?, 1);
    h.stores.user().set_disabled(user, false).await?;
    let (status, _, _) = raw(
        &h,
        Method::POST,
        "/mcp",
        None,
        Some(&issued.access_token),
        Some(initialize),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "revoked tokens stay revoked after enable"
    );
    h.db.teardown().await
}
