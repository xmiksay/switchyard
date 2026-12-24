//! `SY_PASSWORD_LOGIN` (roadmap O1) through the real router: off by default, `POST /login` is a
//! `404` and `GET /login` renders no form; on, a password user still has to pass the account
//! gate (`member`, not disabled) and every refusal is the same generic `401`. Skipped without
//! `TEST_DATABASE_URL`.

mod common;

use anyhow::Result;
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use tower::ServiceExt;

use switchyard::config::Config;
use switchyard::server::build_router;
use switchyard::store::{NewUser, UserStore};

use common::ScratchDb;

const PASSWORD: &str = "correct horse battery staple";

fn router(db: &ScratchDb, password_login: bool) -> Router {
    build_router(db.app_state(Config {
        password_login,
        ..Config::for_tests()
    }))
}

async fn user(db: &ScratchDb, email: &str, perms: &[&str]) -> Result<uuid::Uuid> {
    let user = UserStore::new(db.conn.clone())
        .create(NewUser {
            email: email.to_owned(),
            password: PASSWORD.to_owned(),
            perms: perms.iter().map(|p| p.to_string()).collect(),
        })
        .await?;
    Ok(user.id)
}

/// `(status, Set-Cookie, body)`.
async fn send(router: &Router, req: Request<Body>) -> (StatusCode, Option<String>, String) {
    let response = router.clone().oneshot(req).await.expect("router call");
    let status = response.status();
    let cookie = response
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("reading body")
        .to_bytes();
    (status, cookie, String::from_utf8_lossy(&bytes).into_owned())
}

async fn post_login(router: &Router, email: &str) -> (StatusCode, Option<String>, String) {
    let form = format!(
        "email={}&password={}&next=%2F",
        email.replace('@', "%40"),
        PASSWORD.replace(' ', "+")
    );
    let req = Request::builder()
        .method("POST")
        .uri("/login")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(form))
        .expect("valid request");
    send(router, req).await
}

async fn get_login(router: &Router) -> (StatusCode, String) {
    let req = Request::builder()
        .uri("/login")
        .body(Body::empty())
        .expect("valid request");
    let (status, _, body) = send(router, req).await;
    (status, body)
}

#[tokio::test]
async fn off_by_default_post_is_404_and_no_form_is_rendered() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    user(&db, "member@example.com", &["member"]).await?;
    let router = router(&db, false);

    let (status, cookie, _) = post_login(&router, "member@example.com").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(cookie.is_none());
    let (status, page) = get_login(&router).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!page.contains("<form"), "{page}");
    db.teardown().await
}

#[tokio::test]
async fn on_a_member_gets_a_session_cookie() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    user(&db, "member@example.com", &["member"]).await?;
    let router = router(&db, true);

    let (_, page) = get_login(&router).await;
    assert!(page.contains(r#"<form method="post" action="/login">"#));
    let (status, cookie, _) = post_login(&router, "member@example.com").await;
    assert!(status.is_redirection(), "{status}");
    let cookie = cookie.expect("a session cookie");
    assert!(cookie.starts_with(switchyard::server::auth::SESSION_COOKIE_NAME));
    db.teardown().await
}

#[tokio::test]
async fn on_the_account_gate_still_refuses_disabled_and_non_members() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    let disabled = user(&db, "disabled@example.com", &["member"]).await?;
    UserStore::new(db.conn.clone())
        .set_disabled(disabled, true)
        .await?;
    user(&db, "outsider@example.com", &["endpoint.crm.call"]).await?;
    let router = router(&db, true);

    for email in ["disabled@example.com", "outsider@example.com"] {
        let (status, cookie, page) = post_login(&router, email).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{email}");
        assert!(cookie.is_none(), "{email}");
        assert!(
            page.contains("invalid email or password"),
            "{email}: {page}"
        );
    }
    db.teardown().await
}

/// With `SY_PASSWORD_LOGIN` off a password account is inert: whatever session, OAuth token or
/// service token it already holds gets the same `401` as a disabled account (`principal::gate`).
#[tokio::test]
async fn off_every_credential_of_a_password_account_is_refused() -> Result<()> {
    let Some(db) = ScratchDb::create().await? else {
        return Ok(());
    };
    db.migrate_up().await?;
    let user_id = user(&db, "member@example.com", &["member"]).await?;
    let stores = switchyard::store::Stores::for_tests(db.conn.clone());
    let cookie = db.session_cookie(user_id).await?;
    let service_token = stores
        .service_token()
        .mint(user_id, "t".into(), None, Default::default(), true)
        .await?
        .plaintext;
    let (client, _) = stores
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
    let oauth_token = stores
        .oauth()
        .issue_token(
            switchyard::store::TokenGrant {
                grant_id: None,
                client_id: client.id,
                user_id,
                scope: Some("mcp".into()),
                resource: None,
            },
            std::time::Duration::from_secs(300),
            None,
        )
        .await?
        .access_token;

    for (password_login, expected) in [(true, StatusCode::OK), (false, StatusCode::UNAUTHORIZED)] {
        let router = router(&db, password_login);
        let req = Request::builder()
            .uri("/api/tokens")
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .expect("valid request");
        let (status, _, body) = send(&router, req).await;
        assert_eq!(
            status, expected,
            "session, password_login={password_login}: {body}"
        );
        for (kind, token) in [("oauth", &oauth_token), ("service", &service_token)] {
            let req = Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#,
                ))
                .expect("valid request");
            let (status, _, body) = send(&router, req).await;
            assert_eq!(
                status, expected,
                "{kind} token, password_login={password_login}: {body}"
            );
        }
    }
    db.teardown().await
}
