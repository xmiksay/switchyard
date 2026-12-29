//! `GET /api/expiring` (#66) at its edges: a runner's pending renewal, how far back an expired
//! MCP connection stays listed, and space authorizations read from metadata alone (a pending
//! edit, a revocation).

use std::time::Duration;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use chrono::{DateTime, Utc};
use sea_orm::ConnectionTrait;
use serde_json::{Value, json};

use switchyard::model::Scope;
use switchyard::store::{NewOauthClient, TokenGrant};

use crate::api_support::{self, admin, approve_all, setup};
use crate::expiring::{DAY, authorization, item, names, report, runner, set, token_auth};

fn expires_at(item: &Value) -> Option<DateTime<Utc>> {
    item["expires_at"].as_str()?.parse().ok()
}

#[tokio::test]
async fn a_runner_expires_with_its_pending_renewal() -> Result<()> {
    let h = setup().await?;
    let (a, a_cookie) = h.cookie_for(&["member"]).await?;
    let id = runner(&h, "a-run", Scope::User(a), 3).await?;
    let before = report(&h, &a_cookie).await;
    assert_eq!(item(&before, "a-run")["bucket"], "week", "{before:#}");

    // A renewal issued but never acked (`token_ack` lost): the new token already signs in.
    let (_, renewed) = h
        .stores
        .runner()
        .renew(id, Duration::from_secs(20 * DAY))
        .await?;
    let after = report(&h, &a_cookie).await;
    let r = item(&after, "a-run");
    assert_eq!(r["bucket"], "month", "{after:#}");
    let shown = expires_at(r).unwrap_or_default();
    assert!(
        (shown - renewed).num_seconds().abs() <= 1,
        "{shown} vs {renewed}"
    );
    Ok(())
}

#[tokio::test]
async fn an_expired_mcp_connection_drops_off_after_the_horizon() -> Result<()> {
    let h = setup().await?;
    let (a, a_cookie) = h.cookie_for(&["member"]).await?;
    let oauth = h.stores.oauth();
    for (name, started_days_ago) in [("recent", 35), ("ancient", 65), ("live", 0)] {
        let (client, _) = oauth
            .register_client(
                NewOauthClient {
                    client_name: name.into(),
                    redirect_uris: vec!["http://127.0.0.1/cb".into()],
                    grant_types: vec!["authorization_code".into(), "refresh_token".into()],
                    token_endpoint_auth_method: "none".into(),
                    scope: None,
                },
                false,
            )
            .await?;
        let issued = oauth
            .issue_token(
                TokenGrant {
                    client_id: client.id,
                    user_id: a,
                    grant_id: None,
                    scope: None,
                    resource: None,
                },
                Duration::from_secs(3600),
                Some(Duration::from_secs(30 * DAY)),
            )
            .await?;
        // The family's absolute lifetime (30 days) runs from its first issuance: begun 35 days
        // ago it expired 5 days ago, begun 65 days ago 35 days ago — past the report's horizon.
        h.db.conn
            .execute_unprepared(&format!(
                "UPDATE oauth_tokens SET created_at = now() - interval '{started_days_ago} days' \
                 WHERE family_id = '{}'",
                issued.family_id
            ))
            .await?;
    }
    let mine = report(&h, &a_cookie).await;
    assert_eq!(
        names(&mine),
        set(&[("mcp_client", "recent"), ("mcp_client", "live")]),
        "{mine:#}"
    );
    assert_eq!(item(&mine, "recent")["bucket"], "expired");
    Ok(())
}

#[tokio::test]
async fn space_authorizations_come_from_metadata() -> Result<()> {
    let h = setup().await?;
    authorization(&h, &h.admin_cookie, token_auth("edited", "space", Some(4))).await;
    authorization(&h, &h.admin_cookie, token_auth("revoked", "space", Some(4))).await;
    approve_all(&h).await;
    // A pending edit of an approved authorization: still the live row's expiry, not a draft.
    let (status, resp) = admin(
        &h,
        Method::PUT,
        "/api/authorizations/edited",
        Some(json!({"kind": "token", "header_name": "X-Token",
                    "expires_at": Utc::now() + chrono::Duration::days(4)})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resp:?}");
    let (status, _) = api_support::with_cookie(
        &h,
        &h.admin_cookie,
        Method::POST,
        "/api/authorizations/revoked/revoke",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let admins = report(&h, &h.admin_cookie).await;
    assert_eq!(
        names(&admins),
        set(&[("authorization", "edited")]),
        "{admins:#}"
    );
    let edited = item(&admins, "edited");
    assert_eq!(edited["draft"], false);
    assert_eq!(edited["authorization_kind"], "token");
    assert_eq!(edited["scope"], "space");
    assert_eq!(edited["bucket"], "week");
    Ok(())
}
