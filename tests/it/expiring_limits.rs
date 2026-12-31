//! `GET /api/expiring` (#66) at its edges: how long an expired item stays listed (the retention
//! window) and space authorizations read from metadata alone (a pending edit, a revocation).

use std::time::Duration;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use chrono::Utc;
use sea_orm::ConnectionTrait;
use serde_json::json;
use uuid::Uuid;

use switchyard::store::{NewOauthClient, TokenGrant};

use crate::api_support::{self, Harness, admin, approve_all, setup, setup_with};
use crate::expiring::{DAY, authorization, item, mcp_grant, names, report, set, token, token_auth};

async fn mcp_client(h: &Harness, user: Uuid, name: &str, started_days_ago: i64) -> Result<()> {
    let oauth = h.stores.oauth();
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
        .issue_token_for_tests(
            TokenGrant {
                client_id: client.id,
                user_id: user,
                grant_id: Some(mcp_grant(h, user, client.id).await?),
                scope: None,
                resource: None,
            },
            Duration::from_secs(3600),
            Some(Duration::from_secs(30 * DAY)),
        )
        .await?;
    // The family's absolute lifetime (30 days) runs from its first issuance.
    h.db.conn
        .execute_unprepared(&format!(
            "UPDATE oauth_tokens SET created_at = now() - interval '{started_days_ago} days' \
             WHERE family_id = '{}'",
            issued.family_id
        ))
        .await?;
    Ok(())
}

/// A personal token that expired `days_ago` days ago.
async fn expired_token(h: &Harness, owner: Uuid, label: &str, days_ago: i64) -> Result<()> {
    let id = token(h, owner, label, Some(1)).await?;
    h.db.conn
        .execute_unprepared(&format!(
            "UPDATE service_tokens SET expires_at = now() - interval '{days_ago} days' \
             WHERE id = '{id}'"
        ))
        .await?;
    Ok(())
}

/// Expired items stay as long as retention would keep them (`SY_RETENTION_DAYS`, 30 in the
/// harness): nothing purges service tokens, nor an MCP connection whose grant outlived it, so the
/// window does.
#[tokio::test]
async fn expired_items_stay_for_the_retention_window() -> Result<()> {
    for (retention, expected) in [
        (
            None,
            &[
                ("service_token", "tok-recent"),
                ("mcp_client", "mcp-recent"),
                ("mcp_client", "live"),
            ][..],
        ),
        (
            Some("0"),
            &[
                ("service_token", "tok-recent"),
                ("service_token", "tok-old"),
                ("mcp_client", "mcp-recent"),
                ("mcp_client", "mcp-old"),
                ("mcp_client", "live"),
            ][..],
        ),
    ] {
        let env: Vec<(&str, &str)> = retention
            .map(|d| ("SY_RETENTION_DAYS", d))
            .into_iter()
            .collect();
        let h = setup_with(&env).await?;
        let (a, a_cookie) = h.cookie_for(&["member"]).await?;
        expired_token(&h, a, "tok-recent", 29).await?;
        expired_token(&h, a, "tok-old", 31).await?;
        // Begun 35 days ago it expired 5 days ago; begun 65 days ago, 35 days ago.
        mcp_client(&h, a, "mcp-recent", 35).await?;
        mcp_client(&h, a, "mcp-old", 65).await?;
        mcp_client(&h, a, "live", 0).await?;
        let mine = report(&h, &a_cookie).await;
        assert_eq!(
            names(&mine),
            set(expected),
            "retention {retention:?}: {mine:#}"
        );
        assert_eq!(item(&mine, "mcp-recent")["bucket"], "expired");
    }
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

/// A pending edit that changes an approved authorization's kind: the report names the live
/// credential's kind (what its expiry belongs to), not the draft's.
#[tokio::test]
async fn an_authorizations_kind_is_the_live_rows() -> Result<()> {
    let h = setup().await?;
    authorization(
        &h,
        &h.admin_cookie,
        token_auth("switching", "space", Some(4)),
    )
    .await;
    approve_all(&h).await;
    let (status, resp) = admin(
        &h,
        Method::PUT,
        "/api/authorizations/switching",
        Some(json!({"kind": "delegated", "flow": "obo",
                    "expires_at": Utc::now() + chrono::Duration::days(4)})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resp:?}");
    let admins = report(&h, &h.admin_cookie).await;
    let switching = item(&admins, "switching");
    assert_eq!(switching["authorization_kind"], "token", "{admins:#}");
    assert_eq!(switching["draft"], false);
    assert_eq!(switching["bucket"], "week");
    Ok(())
}
