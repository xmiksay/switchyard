//! `GET /api/expiring` (#66) and runners: only one not connected to the hub is listed (a
//! connected runner renews its own token), an expired one stays until it is revoked or deleted
//! whatever its age, and a renewal it never acked does not change its expiry.

use std::collections::BTreeSet;
use std::time::Duration;

use anyhow::Result;
use chrono::{DateTime, Utc};
use sea_orm::ConnectionTrait;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use switchyard::model::Scope;
use switchyard::runner::hub::ConnInfo;

use crate::api_support::setup;
use crate::expiring::{DAY, item, names, report, runner, set};

fn expires_at(item: &Value) -> Option<DateTime<Utc>> {
    item["expires_at"].as_str()?.parse().ok()
}

#[tokio::test]
async fn only_runners_off_the_hub_are_listed() -> Result<()> {
    let h = setup().await?;
    let online = runner(&h, "online", Scope::Space, 3).await?;
    runner(&h, "offline", Scope::Space, 3).await?;
    let (tx, _rx) = mpsc::unbounded_channel();
    let conn = h.state.hub.connect(
        online,
        ConnInfo {
            name: "online".into(),
            scope: Scope::Space,
            labels: BTreeSet::new(),
            capacity: 1,
            k8s: false,
        },
        tx,
    );
    assert!(conn.is_some());
    let admins = report(&h, &h.admin_cookie).await;
    assert_eq!(names(&admins), set(&[("runner", "offline")]), "{admins:#}");
    assert_eq!(admins["badge"], json!({"week": 1, "month": 1}));

    if let Some(conn) = conn {
        h.state.hub.disconnect(online, conn);
    }
    let after = report(&h, &h.admin_cookie).await;
    assert_eq!(
        names(&after),
        set(&[("runner", "online"), ("runner", "offline")]),
        "a disconnected runner is listed again: {after:#}"
    );
    Ok(())
}

#[tokio::test]
async fn an_expired_runner_stays_until_revoked() -> Result<()> {
    let h = setup().await?;
    let (a, a_cookie) = h.cookie_for(&["member"]).await?;
    let id = runner(&h, "ancient", Scope::User(a), 3).await?;
    h.db.conn
        .execute_unprepared(&format!(
            "UPDATE runners SET token_expires_at = now() - interval '400 days' WHERE id = '{id}'"
        ))
        .await?;
    let mine = report(&h, &a_cookie).await;
    assert_eq!(
        item(&mine, "ancient")["bucket"],
        "expired",
        "past the retention window, still listed: {mine:#}"
    );
    h.stores.runner().revoke(id).await?;
    let after = report(&h, &a_cookie).await;
    assert!(names(&after).is_empty(), "{after:#}");
    Ok(())
}

#[tokio::test]
async fn an_unacked_renewal_does_not_change_the_expiry() -> Result<()> {
    let h = setup().await?;
    let (a, a_cookie) = h.cookie_for(&["member"]).await?;
    let id = runner(&h, "a-run", Scope::User(a), 3).await?;
    let before = report(&h, &a_cookie).await;
    let shown = expires_at(item(&before, "a-run"));
    assert_eq!(item(&before, "a-run")["bucket"], "week", "{before:#}");

    // A renewal issued but never acked (`token_ack` lost): the report keeps the current token's.
    h.stores
        .runner()
        .renew(id, Duration::from_secs(20 * DAY))
        .await?;
    let after = report(&h, &a_cookie).await;
    let r = item(&after, "a-run");
    assert_eq!(r["bucket"], "week", "{after:#}");
    assert_eq!(expires_at(r), shown);
    Ok(())
}
