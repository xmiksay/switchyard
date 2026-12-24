//! `secrets status|rotate` over every sealed column (identity §8, roadmap 2b "šifrování a
//! rotace"): values sealed under an old key move to the active one, a dry run writes nothing,
//! the old key can then be dropped, a value no key opens is reported and left alone, a
//! ciphertext copied into another row does not open there, and the registry matches the columns
//! the schema marks `'sealed'`.
//!
//! Values are sealed the only way a secret reaches the database: through the session API, served
//! by a router whose `SY_SECRET_KEYS` is the key under test.

mod common;

use std::sync::Arc;

use anyhow::Result;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use base64::Engine as _;
use sea_orm::{ConnectionTrait, Statement};
use serde_json::{Value, json};
use tower::ServiceExt;

use common::ScratchDb;
use switchyard::config::Config;
use switchyard::model::Scope;
use switchyard::secret::Keyring;
use switchyard::store::{SEALED_COLUMNS, Stores};

fn spec(keys: &[(&str, u8)]) -> String {
    keys.iter()
        .map(|(kid, b)| {
            format!(
                "{kid}:{}",
                base64::engine::general_purpose::STANDARD.encode([*b; 32])
            )
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn stores_with(db: &ScratchDb, keys: &[(&str, u8)]) -> Stores {
    Stores::new(
        db.conn.clone(),
        Arc::new(Keyring::parse(&spec(keys)).expect("keys")),
    )
}

/// POSTs `body` to `path` as `user`, sealing with `keys`.
async fn post(
    db: &ScratchDb,
    keys: &[(&str, u8)],
    user: uuid::Uuid,
    path: &str,
    body: Value,
) -> Result<()> {
    let keys = spec(keys);
    let cfg = Config::from_lookup(|k| match k {
        "DATABASE_URL" => Some("postgres://unused/unused".to_owned()),
        "SY_SECRET_KEYS" => Some(keys.clone()),
        "SY_PASSWORD_LOGIN" => Some("true".to_owned()),
        _ => None,
    })?;
    let router = switchyard::server::build_router(db.app_state(cfg));
    let request = Request::post(path)
        .header(header::COOKIE, db.session_cookie(user).await?)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let response = router.oneshot(request).await?;
    assert_eq!(response.status(), StatusCode::CREATED, "{path} {body}");
    Ok(())
}

async fn token(db: &ScratchDb, keys: &[(&str, u8)], user: uuid::Uuid, slug: &str) -> Result<()> {
    post(
        db,
        keys,
        user,
        "/api/authorizations",
        json!({"slug": slug, "kind": "token", "credential": format!("{slug}-secret")}),
    )
    .await
}

async fn setup() -> Result<Option<(ScratchDb, uuid::Uuid)>> {
    let Some(db) = ScratchDb::create().await? else {
        eprintln!("TEST_DATABASE_URL unset — skipping");
        return Ok(None);
    };
    db.migrate_up().await?;
    let user = db.create_user().await?;
    Ok(Some((db, user)))
}

#[tokio::test]
async fn rotate_moves_every_sealed_value_to_the_active_key() -> Result<()> {
    let Some((db, user)) = setup().await? else {
        return Ok(());
    };
    let k1 = [("k1", 1)];
    token(&db, &k1, user, "tok-rot").await?;
    post(
        &db,
        &k1,
        user,
        "/api/external_apps",
        json!({"slug": "app-rot", "issuer": "https://idp.example.com", "client_id": "c", "client_secret": "rot-app"}),
    )
    .await?;

    let both = stores_with(&db, &[("k2", 2), ("k1", 1)]);
    let before = both.sealed().status().await?;
    assert!(before.keys().all(|(_, kid)| kid == "k1"), "{before:?}");
    assert_eq!(before.len(), 2, "{before:?}");

    let dry = both.sealed().rotate(true, 1).await?;
    assert_eq!(dry.rewrapped, 2);
    assert_eq!(
        both.sealed().status().await?,
        before,
        "a dry run writes nothing"
    );

    let done = both.sealed().rotate(false, 1).await?;
    assert_eq!((done.rewrapped, done.skipped, done.unreadable), (2, 0, 0));
    let after = both.sealed().status().await?;
    assert!(after.keys().all(|(_, kid)| kid == "k2"), "{after:?}");
    assert_eq!(
        both.sealed().rotate(false, 500).await?.rewrapped,
        0,
        "idempotent"
    );

    // The old key can go: everything opens under the new one alone.
    let only_new = stores_with(&db, &[("k2", 2)]);
    let auth = only_new
        .authorization()
        .get(Scope::User(user), &"tok-rot".parse()?)
        .await?
        .expect("authorization opens");
    assert!(auth.credential.is_some());
    let app = only_new
        .external_app()
        .get(Scope::User(user), &"app-rot".parse()?)
        .await?
        .expect("app opens");
    assert!(app.client_secret.is_some());

    // Never plaintext at rest.
    let raw = db
        .conn
        .query_one(Statement::from_string(
            db.conn.get_database_backend(),
            "SELECT credential::text AS c FROM authorizations".to_owned(),
        ))
        .await?
        .and_then(|r| r.try_get::<String>("", "c").ok())
        .unwrap_or_default();
    assert!(!raw.contains("tok-rot-secret"), "{raw}");
    db.teardown().await
}

#[tokio::test]
async fn an_unreadable_or_moved_value_is_reported_and_left_untouched() -> Result<()> {
    let Some((db, user)) = setup().await? else {
        return Ok(());
    };
    // Sealed with a key the rotation does not know.
    token(&db, &[("k9", 9)], user, "tok-lost").await?;
    // A good value copied into another row: its AAD names the original row, so it must not open.
    token(&db, &[("k1", 1)], user, "tok-source").await?;
    token(&db, &[("k1", 1)], user, "tok-victim").await?;
    db.conn
        .execute(Statement::from_string(
            db.conn.get_database_backend(),
            "UPDATE authorizations SET credential = (SELECT credential FROM authorizations \
             WHERE slug = 'tok-source') WHERE slug = 'tok-victim'"
                .to_owned(),
        ))
        .await?;

    let rotating = stores_with(&db, &[("k2", 2), ("k1", 1)]);
    let report = rotating.sealed().rotate(false, 500).await?;
    assert_eq!(report.rewrapped, 1, "only the intact row moves");
    assert_eq!(
        report.unreadable, 2,
        "the unknown kid and the moved ciphertext"
    );
    let status = rotating.sealed().status().await?;
    let col = "authorizations.credential".to_owned();
    assert_eq!(
        status.get(&(col.clone(), "k9".to_owned())),
        Some(&1),
        "left as it was"
    );
    assert_eq!(
        status.get(&(col, "k1".to_owned())),
        Some(&1),
        "left as it was"
    );
    db.teardown().await
}

#[tokio::test]
async fn the_registry_is_every_column_the_schema_marks_sealed() -> Result<()> {
    let Some((db, _)) = setup().await? else {
        return Ok(());
    };
    let stores = Stores::for_tests(db.conn.clone());
    let commented = stores.sealed().commented_columns().await?;
    let mut registered: Vec<(String, String)> = SEALED_COLUMNS
        .iter()
        .map(|c| (c.table.to_owned(), c.column.to_owned()))
        .collect();
    registered.sort();
    assert_eq!(commented, registered);
    db.teardown().await
}
