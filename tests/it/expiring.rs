//! `GET /api/expiring` (#66): a user sees their own expiring tokens, authorizations, runners and
//! MCP clients, an `admin` the space's too — never another user's, not even an admin. Already
//! expired is listed, beyond 30 days, without an expiry or revoked is not, and no item carries a
//! secret. The edges (badges, runners' connection, the retention window) are in
//! `expiring_limits`.

use std::collections::BTreeSet;
use std::time::Duration;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use chrono::Utc;
use sea_orm::ConnectionTrait;
use serde_json::{Value, json};
use uuid::Uuid;

use switchyard::model::Scope;
use switchyard::secret::Secret;
use switchyard::store::{NewGrant, NewOauthClient, TokenGrant};

use crate::api_support::{self, Harness, admin, approve_all, bearer, setup};

pub(crate) const DAY: u64 = 24 * 3600;

pub(crate) async fn report(h: &Harness, cookie: &str) -> Value {
    let (status, body) =
        api_support::with_cookie(h, cookie, Method::GET, "/api/expiring", None).await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    body
}

/// `(kind, name)` of every item, and the item named `name`.
pub(crate) fn names(report: &Value) -> BTreeSet<(String, String)> {
    report["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|i| {
            let s = |k: &str| i[k].as_str().unwrap_or_default().to_owned();
            (s("kind"), s("name"))
        })
        .collect()
}

pub(crate) fn item<'a>(report: &'a Value, name: &str) -> &'a Value {
    report["items"]
        .as_array()
        .and_then(|items| items.iter().find(|i| i["name"] == name))
        .unwrap_or(&Value::Null)
}

pub(crate) fn set(pairs: &[(&str, &str)]) -> BTreeSet<(String, String)> {
    pairs
        .iter()
        .map(|(k, n)| ((*k).to_owned(), (*n).to_owned()))
        .collect()
}

pub(crate) async fn token(
    h: &Harness,
    owner: Uuid,
    label: &str,
    days: Option<i64>,
) -> Result<Uuid> {
    let expires_at = days.map(|d| Utc::now() + chrono::Duration::days(d));
    let minted = h
        .stores
        .service_token()
        .mint(owner, label.to_owned(), expires_at, BTreeSet::new(), false)
        .await?;
    Ok(minted.record.id)
}

pub(crate) async fn runner(h: &Harness, name: &str, scope: Scope, ttl_days: u64) -> Result<Uuid> {
    let (r, _) = h
        .stores
        .runner()
        .create(
            name,
            scope,
            &BTreeSet::new(),
            None,
            Duration::from_secs(ttl_days * DAY),
        )
        .await?;
    Ok(r.id)
}

/// An MCP grant of `user` for OAuth client `client`, as the consent round stores it.
pub(crate) async fn mcp_grant(h: &Harness, user: Uuid, client: Uuid) -> Result<Uuid> {
    Ok(h.stores
        .grant()
        .create(NewGrant {
            user_id: user,
            kind: "mcp",
            oauth_client_id: Some(client),
            refresh_token: Secret::for_tests("idp-refresh-SECRET"),
            access_expires_at: Utc::now(),
        })
        .await?)
}

pub(crate) async fn authorization(h: &Harness, cookie: &str, body: Value) {
    let (status, resp) =
        api_support::with_cookie(h, cookie, Method::POST, "/api/authorizations", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{resp:?}");
}

pub(crate) fn token_auth(slug: &str, scope: &str, days: Option<i64>) -> Value {
    let mut body = json!({"slug": slug, "scope": scope, "kind": "token",
                          "credential": format!("SECRET-{slug}")});
    if let Some(d) = days {
        body["expires_at"] = json!(Utc::now() + chrono::Duration::days(d));
    }
    body
}

#[tokio::test]
async fn each_caller_sees_only_their_own_and_admin_the_space() -> Result<()> {
    let h = setup().await?;
    let (a, a_cookie) = h.cookie_for(&["member"]).await?;
    let (b, b_cookie) = h.cookie_for(&["member", "editor", "approver"]).await?;

    // Personal tokens: within a week, beyond the horizon, never, revoked, already expired.
    token(&h, a, "a-soon", Some(3)).await?;
    token(&h, a, "a-far", Some(60)).await?;
    token(&h, a, "a-never", None).await?;
    let revoked = token(&h, a, "a-revoked", Some(2)).await?;
    h.stores.service_token().revoke(revoked).await?;
    let expired = token(&h, a, "a-expired", Some(1)).await?;
    h.db.conn
        .execute_unprepared(&format!(
            "UPDATE service_tokens SET expires_at = now() - interval '2 days' WHERE id = '{expired}'"
        ))
        .await?;
    token(&h, b, "b-soon", Some(5)).await?;
    token(&h, h.admin_id, "admin-month", Some(20)).await?;

    // A space token over an (approved) space endpoint.
    let (status, resp) = admin(
        &h,
        Method::POST,
        "/api/endpoints",
        Some(json!({"slug": "space-ep", "scope": "space", "items": []})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{resp:?}");
    // An approved space authorization; then one left as a never-approved draft.
    authorization(
        &h,
        &h.admin_cookie,
        token_auth("space-live", "space", Some(4)),
    )
    .await;
    approve_all(&h).await;
    authorization(
        &h,
        &h.admin_cookie,
        token_auth("space-draft", "space", Some(2)),
    )
    .await;
    authorization(
        &h,
        &h.admin_cookie,
        token_auth("space-never", "space", None),
    )
    .await;
    let (status, resp) = admin(
        &h,
        Method::POST,
        "/api/tokens",
        Some(
            json!({"label": "space-tok", "scope": "space", "endpoints": ["space-ep"],
                    "expires_in_days": 6}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{resp:?}");
    let space_token_secret = resp["token"].as_str().unwrap_or_default().to_owned();
    assert!(!space_token_secret.is_empty());

    // Personal authorizations.
    authorization(&h, &a_cookie, token_auth("a-auth", "personal", Some(10))).await;
    authorization(
        &h,
        &a_cookie,
        token_auth("a-auth-far", "personal", Some(45)),
    )
    .await;
    authorization(
        &h,
        &a_cookie,
        token_auth("a-auth-gone", "personal", Some(3)),
    )
    .await;
    let (status, _) = api_support::with_cookie(
        &h,
        &a_cookie,
        Method::POST,
        "/api/authorizations/a-auth-gone/revoke",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    authorization(&h, &b_cookie, token_auth("b-auth", "personal", Some(1))).await;

    // Runners.
    runner(&h, "space-run", Scope::Space, 5).await?;
    runner(&h, "space-run-far", Scope::Space, 90).await?;
    runner(&h, "a-run", Scope::User(a), 25).await?;
    let gone = runner(&h, "a-run-revoked", Scope::User(a), 2).await?;
    h.stores.runner().revoke(gone).await?;
    runner(&h, "b-run", Scope::User(b), 2).await?;

    let mine = report(&h, &a_cookie).await;
    assert_eq!(
        names(&mine),
        set(&[
            ("service_token", "a-soon"),
            ("service_token", "a-expired"),
            ("authorization", "a-auth"),
            ("runner", "a-run"),
        ]),
        "{mine:#}"
    );
    assert_eq!(mine["counts"], json!({"expired": 1, "week": 1, "month": 2}));
    assert_eq!(mine["badge"], json!({"week": 2, "month": 4}));
    assert_eq!(mine["items"][0]["name"], "a-expired", "soonest first");
    assert_eq!(item(&mine, "a-expired")["bucket"], "expired");
    assert_eq!(item(&mine, "a-soon")["bucket"], "week");
    assert_eq!(item(&mine, "a-run")["bucket"], "month");
    let a_auth = item(&mine, "a-auth");
    assert_eq!(a_auth["id"], "a-auth");
    assert_eq!(a_auth["scope"], "personal");
    assert_eq!(a_auth["authorization_kind"], "token");
    assert_eq!(a_auth["draft"], false);

    let theirs = report(&h, &b_cookie).await;
    assert_eq!(
        names(&theirs),
        set(&[
            ("service_token", "b-soon"),
            ("authorization", "b-auth"),
            ("runner", "b-run"),
        ]),
        "an editor/approver sees no space items: {theirs:#}"
    );

    let admins = report(&h, &h.admin_cookie).await;
    assert_eq!(
        names(&admins),
        set(&[
            ("service_token", "admin-month"),
            ("space_token", "space-tok"),
            ("authorization", "space-live"),
            ("authorization", "space-draft"),
            ("runner", "space-run"),
        ]),
        "an admin sees the space and their own, never another user's: {admins:#}"
    );
    assert_eq!(item(&admins, "space-draft")["draft"], true);
    assert_eq!(item(&admins, "space-live")["draft"], false);
    assert_eq!(item(&admins, "space-tok")["scope"], "space");

    // No secret, hash or token prefix anywhere.
    for body in [&mine, &theirs, &admins] {
        let text = body.to_string();
        for leak in [
            "SECRET-",
            "hash",
            "token_prefix",
            "credential",
            &space_token_secret,
        ] {
            assert!(!text.contains(leak), "{leak:?} in {text}");
        }
    }

    // Session only.
    let (status, _) = bearer(&h, Method::GET, "/api/expiring", &h.mcp_token, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    Ok(())
}

#[tokio::test]
async fn mcp_clients_expire_with_their_newest_live_family() -> Result<()> {
    let h = setup().await?;
    let (a, a_cookie) = h.cookie_for(&["member"]).await?;
    let (b, b_cookie) = h.cookie_for(&["member"]).await?;
    let oauth = h.stores.oauth();
    let client = |name: &str| NewOauthClient {
        client_name: name.into(),
        redirect_uris: vec!["http://127.0.0.1/cb".into()],
        grant_types: vec!["authorization_code".into(), "refresh_token".into()],
        token_endpoint_auth_method: "none".into(),
        scope: None,
    };
    let issue = |client_id: Uuid, user_id: Uuid, grant_id: Option<Uuid>| {
        oauth.issue_token_for_tests(
            TokenGrant {
                client_id,
                user_id,
                grant_id,
                scope: None,
                resource: None,
            },
            Duration::from_secs(3600),
            Some(Duration::from_secs(30 * DAY)),
        )
    };
    let (cc, _) = oauth.register_client(client("claude-code"), false).await?;
    let (old, _) = oauth.register_client(client("old-client"), false).await?;
    let (gone, _) = oauth
        .register_client(client("revoked-client"), false)
        .await?;
    let (no_refresh, _) = oauth.register_client(client("access-only"), false).await?;

    let (grant, old_grant, b_grant) = (
        mcp_grant(&h, a, cc.id).await?,
        mcp_grant(&h, a, old.id).await?,
        mcp_grant(&h, b, cc.id).await?,
    );
    issue(cc.id, a, Some(grant)).await?;
    // A family begun 40 days ago is past its absolute lifetime, however fresh its refresh row.
    let stale = issue(old.id, a, Some(old_grant)).await?;
    h.db.conn
        .execute_unprepared(&format!(
            "UPDATE oauth_tokens SET created_at = now() - interval '40 days' \
             WHERE family_id = '{}'",
            stale.family_id
        ))
        .await?;
    let killed = issue(gone.id, a, Some(mcp_grant(&h, a, gone.id).await?)).await?;
    h.db.conn
        .execute_unprepared(&format!(
            "UPDATE oauth_tokens SET revoked = true WHERE family_id = '{}'",
            killed.family_id
        ))
        .await?;
    oauth
        .issue_token_for_tests(
            TokenGrant {
                client_id: no_refresh.id,
                user_id: a,
                grant_id: None,
                scope: None,
                resource: None,
            },
            Duration::from_secs(3600),
            None,
        )
        .await?;
    issue(cc.id, b, Some(b_grant)).await?;
    // Without a grant (dev password login) nothing could revoke it: not reported.
    let (password, _) = oauth
        .register_client(client("password-client"), false)
        .await?;
    issue(password.id, a, None).await?;

    let mine = report(&h, &a_cookie).await;
    assert_eq!(
        names(&mine),
        set(&[("mcp_client", "claude-code"), ("mcp_client", "old-client")]),
        "{mine:#}"
    );
    let live = item(&mine, "claude-code");
    assert_eq!(live["bucket"], "month", "the family's 30-day ceiling");
    assert_eq!(live["id"], json!(cc.id));
    assert_eq!(live["grant_id"], json!(grant));
    assert_eq!(live["scope"], "personal");
    assert_eq!(
        live["routine"], true,
        "a live client is due within 30 days by design"
    );
    let expired = item(&mine, "old-client");
    assert_eq!(expired["bucket"], "expired");
    assert_eq!(expired["routine"], false);
    assert_eq!(expired["grant_id"], json!(old_grant));
    // A live MCP client is always due within 30 days: the `month` badge counts it only within 7
    // days, an expired one in both.
    assert_eq!(mine["counts"], json!({"expired": 1, "week": 0, "month": 1}));
    assert_eq!(mine["badge"], json!({"week": 1, "month": 1}));
    assert!(!mine.to_string().contains("SECRET"));

    let theirs = report(&h, &b_cookie).await;
    assert_eq!(
        names(&theirs),
        set(&[("mcp_client", "claude-code")]),
        "{theirs:#}"
    );
    assert_eq!(item(&theirs, "claude-code")["grant_id"], json!(b_grant));
    let admins = report(&h, &h.admin_cookie).await;
    assert!(
        names(&admins).is_empty(),
        "never another user's: {admins:#}"
    );
    Ok(())
}
