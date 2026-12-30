//! `/api/state` (issue #81): who reads and writes which partition — the space (members read,
//! `admin` writes), a personal one (its owner alone), a draft layer (members read, its author
//! and `admin` write) — someone else's answered as missing, a `hash` entry's value never shown,
//! and every human change audited without its value.

use crate::api_support;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use serde_json::{Value, json};

use api_support::{Harness, admin, bearer, setup, with_cookie};

pub(crate) fn entry(partition: &str, ns: &str, key: &str) -> String {
    format!("/api/state/entry?partition={partition}&namespace={ns}&key={key}")
}

/// A pending space script drafted by `cookie`, and its draft layer's partition name.
pub(crate) async fn draft_layer(h: &Harness, cookie: &str, slug: &str) -> Result<String> {
    let body = json!({"slug": slug, "scope": "space", "source": "1", "output_schema": {}});
    let (status, made) = with_cookie(h, cookie, Method::POST, "/api/scripts", Some(body)).await;
    anyhow::ensure!(status.is_success(), "drafting {slug}: {made:?}");
    let (status, parts) = with_cookie(h, cookie, Method::GET, "/api/state/partitions", None).await;
    anyhow::ensure!(status == StatusCode::OK, "{parts:?}");
    let part = parts["partitions"]
        .as_array()
        .context("partitions")?
        .iter()
        .find(|p| p["slug"] == json!(slug))
        .with_context(|| format!("no draft layer for {slug}: {parts:?}"))?;
    assert_eq!(part["kind"], "draft");
    assert_eq!(part["object_kind"], "script");
    Ok(part["partition"].as_str().context("name")?.to_owned())
}

#[tokio::test]
async fn the_rights_matrix_over_space_personal_and_draft_partitions() -> Result<()> {
    let h = setup().await?;
    let (_, member) = h.cookie_for(&["member"]).await?;
    let (_, drafter) = h.cookie_for(&["member", "editor"]).await?;
    let (_, editor) = h.cookie_for(&["member", "editor"]).await?;
    let put = |v: Value| Some(json!({"value": v}));

    // The space: every member reads, only admin writes.
    let (status, set) = admin(
        &h,
        Method::PUT,
        &entry("space", "ns", "k"),
        put(json!({"a": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{set:?}");
    assert_eq!(set["value"], json!({"a": 1}));
    assert_eq!(set["partition"], "space");
    let (status, list) =
        with_cookie(&h, &member, Method::GET, "/api/state?partition=space", None).await;
    assert_eq!(status, StatusCode::OK, "{list:?}");
    assert_eq!(list["total"], 1);
    assert!(
        list["items"][0].get("value").is_none(),
        "a listing carries no value"
    );
    let (status, got) =
        with_cookie(&h, &member, Method::GET, &entry("space", "ns", "k"), None).await;
    assert_eq!((status, &got["value"]), (StatusCode::OK, &json!({"a": 1})));
    for (method, body) in [(Method::PUT, put(json!(2))), (Method::DELETE, None)] {
        let (status, _) = with_cookie(&h, &editor, method, &entry("space", "ns", "k"), body).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "an editor changes no space state"
        );
    }
    let (status, _) = with_cookie(
        &h,
        &member,
        Method::PATCH,
        &entry("space", "ns", "k"),
        Some(json!({"ttl_ms": 1000})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Personal: its owner alone; nobody can name another user's, an admin included.
    let (status, _) = with_cookie(
        &h,
        &member,
        Method::PUT,
        &entry("personal", "ns", "mine"),
        put(json!("m")),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, own) = with_cookie(
        &h,
        &member,
        Method::GET,
        &entry("personal", "ns", "mine"),
        None,
    )
    .await;
    assert_eq!((status, &own["value"]), (StatusCode::OK, &json!("m")));
    let (status, body) = admin(&h, Method::GET, &entry("personal", "ns", "mine"), None).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "the admin's personal partition is its own"
    );
    assert_eq!(body["error"], "state entry \"ns\"/\"mine\" not found");
    let (_, theirs) = admin(&h, Method::GET, "/api/state?partition=personal", None).await;
    assert_eq!(theirs["total"], 0);

    // A draft layer: members read it, its author and admin write it.
    let layer = draft_layer(&h, &drafter, "drafted").await?;
    let (status, w) = with_cookie(
        &h,
        &drafter,
        Method::PUT,
        &entry(&layer, "ns", "d"),
        put(json!(1)),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the draft's author writes its layer: {w:?}"
    );
    let (status, _) = admin(&h, Method::PUT, &entry(&layer, "ns", "d"), put(json!(2))).await;
    assert_eq!(status, StatusCode::OK, "so does an admin");
    let (status, got) =
        with_cookie(&h, &member, Method::GET, &entry(&layer, "ns", "d"), None).await;
    assert_eq!((status, &got["value"]), (StatusCode::OK, &json!(2)));
    for who in [&member, &editor] {
        let (status, _) = with_cookie(
            &h,
            who,
            Method::PUT,
            &entry(&layer, "ns", "d"),
            put(json!(3)),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "a non-author writes no draft layer"
        );
        let (status, _) =
            with_cookie(&h, who, Method::DELETE, &entry(&layer, "ns", "d"), None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    // The layer reads the space through and marks it; the space never sees the layer.
    let (_, list) = with_cookie(
        &h,
        &member,
        Method::GET,
        &format!("/api/state?partition={layer}"),
        None,
    )
    .await;
    let keys: Vec<(String, bool)> = list["items"]
        .as_array()
        .context("items")?
        .iter()
        .map(|i| {
            (
                i["key"].as_str().unwrap_or_default().to_owned(),
                i["inherited"] == json!(true),
            )
        })
        .collect();
    assert_eq!(keys, [("d".to_owned(), false), ("k".to_owned(), true)]);
    let (_, space) = admin(&h, Method::GET, "/api/state?partition=space", None).await;
    assert_eq!(space["total"], 1);

    // A partition that does not exist (or is not pending) is the same 404 as a refused one.
    let ghost = format!("draft:{}", uuid::Uuid::new_v4());
    let (status, body) =
        with_cookie(&h, &member, Method::GET, &entry(&ghost, "ns", "d"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(
        body["error"]
            .as_str()
            .unwrap_or_default()
            .contains("not found"),
        "{body:?}"
    );
    let (status, _) = admin(&h, Method::GET, &entry("bogus", "ns", "d"), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // The picker shows what each caller may write.
    let (_, parts) = with_cookie(&h, &member, Method::GET, "/api/state/partitions", None).await;
    let writable = |name: &str| {
        parts["partitions"]
            .as_array()
            .and_then(|a| a.iter().find(|p| p["partition"] == json!(name)))
            .map(|p| p["writable"].clone())
    };
    assert_eq!(writable("space"), Some(json!(false)));
    assert_eq!(writable("personal"), Some(json!(true)));
    assert_eq!(writable(&layer), Some(json!(false)));
    assert!(parts["max_keys"].is_u64());

    // A bearer token never reaches it.
    let (status, _) = bearer(&h, Method::GET, "/api/state", &h.mcp_token, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    h.db.teardown().await
}

#[tokio::test]
async fn a_hash_entry_never_shows_its_value() -> Result<()> {
    let h = setup().await?;
    let secret = "s3cret-pin-4711";
    let at = entry("personal", "auth", "pin");
    let (status, set) = admin(&h, Method::PUT, &at, Some(json!({"hash": secret}))).await;
    assert_eq!(status, StatusCode::OK, "{set:?}");
    assert_eq!(set["mode"], "hash");
    assert!(set.get("value").is_none(), "{set:?}");
    let (_, got) = admin(&h, Method::GET, &at, None).await;
    let (_, list) = admin(&h, Method::GET, "/api/state?partition=personal", None).await;
    let (_, retimed) = admin(&h, Method::PATCH, &at, Some(json!({"ttl_ms": 60_000}))).await;
    assert_eq!(
        retimed["mode"], "hash",
        "re-timing keeps the hash: {retimed:?}"
    );
    for body in [&set, &got, &list, &retimed] {
        let text = body.to_string();
        assert!(!text.contains(secret) && !text.contains("argon2"), "{text}");
    }
    assert!(got.get("value").is_none());

    // Still checkable by a script after the re-time; never stored in plain.
    let scope = h.admin_scope();
    let compare = h
        .stores
        .state()
        .compare(scope, "auth", "pin", secret)
        .await?;
    assert_eq!(compare, switchyard::model::StateCompareOutcome::Match);
    let audit = audit_rows(&h).await?;
    assert!(!audit.contains(secret), "{audit}");
    let stored =
        h.db.conn
            .query_one(Statement::from_string(
                DatabaseBackend::Postgres,
                "SELECT hash, value::text AS v FROM state_entries".to_owned(),
            ))
            .await?
            .context("a row")?;
    let hash: String = stored.try_get("", "hash")?;
    assert!(hash.starts_with("$argon2id$") && !hash.contains(secret));
    h.db.teardown().await
}

#[tokio::test]
async fn a_human_write_bumps_the_version_so_a_stale_cas_fails() -> Result<()> {
    let h = setup().await?;
    let state = h.stores.state();
    let scope = switchyard::model::Scope::Space;
    let write = |v| switchyard::model::StateWrite::Value(json!(v));
    let mut version = match state.set(scope, "ns", "k", write(1), None, 100).await? {
        switchyard::model::StateWriteOutcome::Written(v) => v,
        other => anyhow::bail!("{other:?}"),
    };
    let at = entry("space", "ns", "k");
    let edits = [
        (Method::PUT, Some(json!({"value": 2}))),
        (Method::PATCH, Some(json!({"ttl_ms": 60_000}))),
    ];
    for (method, body) in edits {
        let (status, after) = admin(&h, method.clone(), &at, body).await;
        assert_eq!(status, StatusCode::OK, "{after:?}");
        assert!(after["version"].as_i64().context("version")? > version);
        // What a script's `state_cas` calls, with the version it read before the human edit.
        let stale = state
            .cas(scope, "ns", "k", version, write(9), None, 100)
            .await?;
        assert_eq!(
            stale,
            switchyard::model::StateWriteOutcome::VersionMismatch,
            "{method}"
        );
        version = after["version"].as_i64().context("version")?;
    }
    // The UI's own compare-and-swap: a stale expected_version is a 409 and writes nothing.
    let (status, _) = admin(
        &h,
        Method::PUT,
        &at,
        Some(json!({"value": 5, "expected_version": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, ok) = admin(
        &h,
        Method::PUT,
        &at,
        Some(json!({"value": 5, "expected_version": version})),
    )
    .await;
    assert_eq!((status, &ok["value"]), (StatusCode::OK, &json!(5)));
    // A deletion leaves a script nothing to swap.
    let (status, _) = admin(&h, Method::DELETE, &at, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let v = ok["version"].as_i64().context("version")?;
    let stale = state.cas(scope, "ns", "k", v, write(9), None, 100).await?;
    assert_eq!(stale, switchyard::model::StateWriteOutcome::VersionMismatch);
    let (status, _) = admin(&h, Method::DELETE, &at, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    h.db.teardown().await
}

/// Every audit row as text: actor, partition, namespace, key, op, mode, version.
async fn audit_rows(h: &Harness) -> Result<String> {
    let rows =
        h.db.conn
            .query_all(Statement::from_string(
                DatabaseBackend::Postgres,
                "SELECT row_to_json(c)::text AS r FROM state_changes c ORDER BY id".to_owned(),
            ))
            .await?;
    let rows: Vec<String> = rows
        .iter()
        .map(|r| r.try_get("", "r"))
        .collect::<Result<_, _>>()?;
    Ok(rows.join("\n"))
}

#[tokio::test]
async fn every_human_change_is_audited_without_its_value() -> Result<()> {
    let h = setup().await?;
    let at = entry("space", "audit", "k");
    let marker = "value-marker-93127";
    admin(&h, Method::PUT, &at, Some(json!({"value": {"m": marker}}))).await;
    admin(&h, Method::PATCH, &at, Some(json!({"ttl_ms": 60_000}))).await;
    admin(&h, Method::DELETE, &at, None).await;
    // A refused or a no-op change leaves no row.
    admin(&h, Method::DELETE, &at, None).await;
    let rows = h
        .db
        .conn
        .query_all(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT actor_id, scope_kind, namespace, key, op, mode FROM state_changes ORDER BY id"
                .to_owned(),
        ))
        .await?;
    let ops: Vec<(uuid::Uuid, String, String, String, Option<String>)> = rows
        .iter()
        .map(|r| -> Result<_> {
            Ok((
                r.try_get::<uuid::Uuid>("", "actor_id")?,
                r.try_get("", "scope_kind")?,
                format!(
                    "{}/{}",
                    r.try_get::<String>("", "namespace")?,
                    r.try_get::<String>("", "key")?
                ),
                r.try_get("", "op")?,
                r.try_get("", "mode")?,
            ))
        })
        .collect::<Result<_>>()?;
    let me = h.admin_id;
    let row = |op: &str, mode: Option<&str>| {
        (
            me,
            "space".to_owned(),
            "audit/k".to_owned(),
            op.to_owned(),
            mode.map(str::to_owned),
        )
    };
    assert_eq!(
        ops,
        [
            row("set", Some("value")),
            row("ttl", Some("value")),
            row("delete", None)
        ]
    );
    assert!(!audit_rows(&h).await?.contains(marker));
    h.db.teardown().await
}
