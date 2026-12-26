//! Fáze 3 "Hotovo": the static check that a trigger never leads to a delegated instance — on
//! save and enable (`422`), transitively, and on approval (Rozhodnutí 3/O2: the approval goes
//! through, the trigger is marked broken and every fire is refused) — plus who may manage
//! triggers: `admin` alone, in the space alone (Fáze H).

use crate::common;
use crate::nested_support;
use crate::trigger_support;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use switchyard::model::{
    Authorization, AuthorizationKind, DelegatedFlow, EndpointItem, Instance, Origin, Scope,
};
use switchyard::server::triggers::dispatcher::drain;

use common::versions;
use nested_support::{endpoint, service, slug};
use trigger_support::{SECRET, TWorld, github, script, world};

/// A space instance `deleg-inst` over `svc` on a delegated (OBO) authorization, an endpoint `d`
/// listing it, and scripts reaching it directly (`deleg`) and through `endpoint("d", …)`
/// (`via-d`).
async fn delegated(w: &TWorld) -> Result<()> {
    let svc = service(&w.fixture)?;
    let auth = Authorization {
        scope: Scope::Space,
        slug: slug("obo"),
        kind: AuthorizationKind::Delegated(DelegatedFlow::Obo),
        credential: None,
        header_name: "Authorization".into(),
        value_template: "Bearer {token}".into(),
        placement: Default::default(),
        expires_at: None,
        revoked_at: None,
    };
    let inst = Instance {
        scope: Scope::Space,
        slug: slug("deleg-inst"),
        service_slug: Some(svc.slug.clone()),
        authorization: Some(slug("obo")),
        scopes: vec!["api://x/.default".into()],
        audience: None,
        bound_origin: Origin::of(&svc.base_url)?,
    };
    let d = endpoint(
        Scope::Space,
        "d",
        vec![EndpointItem::Instance(slug("deleg-inst"))],
    );
    versions::put(
        &w.stores,
        w.admin_id,
        vec![
            versions::authorization(&auth),
            versions::instance(&inst),
            versions::endpoint(&d),
            versions::script(&script(Scope::Space, "deleg", "1", &["deleg-inst"], &[])),
            versions::script(&script(Scope::Space, "via-d", "1", &[], &["d"])),
        ],
    )
    .await
}

fn hook_body(name: &str, script: &str, enabled: bool) -> Value {
    json!({"slug": name, "scope": "space", "script": script, "verify": github(),
           "secret": SECRET, "enabled": enabled})
}

#[tokio::test]
async fn a_trigger_reaching_a_delegated_instance_cannot_be_enabled() -> Result<()> {
    let w = world().await?;
    delegated(&w).await?;
    for target in ["deleg", "via-d"] {
        let (status, body) = w
            .create_hook(&w.admin_cookie, hook_body(target, target, true))
            .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{target}: {body:?}"
        );
        assert!(body.to_string().contains("deleg-inst"), "{body:?}");
    }
    // Disabled it saves — broken, with its problems.
    let (status, view) = w
        .create_hook(&w.admin_cookie, hook_body("off", "deleg", false))
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(view["broken"], true);
    let (status, _) = w
        .json(
            Method::PUT,
            "/api/hooks/off",
            None,
            Some(&w.admin_cookie),
            Some(hook_body("off", "deleg", true)),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    Ok(())
}

#[tokio::test]
async fn an_approval_that_breaks_a_hook_marks_it_and_every_fire_is_refused() -> Result<()> {
    let w = world().await?;
    delegated(&w).await?;
    w.space_hook("gh", "echo", json!({})).await;
    // A new version of the hook's script reaches the delegated instance: approved anyway.
    let echo = |instances: &[&str]| script(Scope::Space, "echo", "event()", instances, &[]);
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::script(&echo(&["deleg-inst"]))],
    )
    .await?;
    let (_, view) = w
        .json(
            Method::GET,
            "/api/hooks/gh",
            None,
            Some(&w.admin_cookie),
            None,
        )
        .await;
    assert_eq!(view["broken"], true, "{view:?}");
    assert!(view["problems"].to_string().contains("deleg-inst"));

    w.deliver_signed("gh", "d-1", json!({})).await;
    drain(&w.state).await;
    let d = &w.deliveries("gh").await[0];
    assert_eq!(d.status, "refused");
    assert_eq!(d.run_id, None);

    // The next approval clears it once the script no longer reaches the instance.
    versions::put(&w.stores, w.admin_id, vec![versions::script(&echo(&[]))]).await?;
    let hook = w.stores.hook().get(&slug("gh")).await?.expect("hook");
    assert!(hook.problems.is_empty(), "{:?}", hook.problems);
    Ok(())
}

#[tokio::test]
async fn space_triggers_are_admins_and_secrets_never_leave() -> Result<()> {
    let w = world().await?;
    let (_, editor) = w.cookie(&["member", "editor", "approver"]).await?;
    let (status, _) = w.create_hook(&editor, hook_body("e", "echo", false)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, view) = w
        .create_hook(&w.admin_cookie, hook_body("adm", "echo", true))
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert!(!view.to_string().contains(SECRET));
    // An editor reads the space hook, cannot change it.
    let (status, _) = w
        .json(Method::GET, "/api/hooks/adm", None, Some(&editor), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = w
        .json(Method::DELETE, "/api/hooks/adm", None, Some(&editor), None)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // A space hook may not start a personal script.
    let (owner, _) = w.cookie(&["member"]).await?;
    let theirs = script(Scope::User(owner), "theirs", "1", &[], &[]);
    w.stores
        .script()
        .create(&theirs, &Default::default())
        .await?;
    let (status, _) = w
        .create_hook(&w.admin_cookie, hook_body("x", "theirs", false))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    Ok(())
}

/// Triggers are space-only (Fáze H): a member owns none, and the database knows no trigger
/// grant and no run delegated through one.
#[tokio::test]
async fn there_are_no_personal_triggers_and_no_trigger_grant() -> Result<()> {
    let w = world().await?;
    let (owner, member) = w.cookie(&["member"]).await?;
    let (status, _) = w
        .json(
            Method::POST,
            "/api/schedules",
            None,
            Some(&member),
            Some(json!({"slug": "s", "script": "echo", "cron": "*/5 * * * *"})),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = w
        .create_hook(&member, json!({"slug": "mine", "verify": github()}))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    use sea_orm::ConnectionTrait;
    let grant =
        w.db.conn
            .execute(sea_orm::Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Postgres,
                "INSERT INTO grants (id, user_id, kind, refresh_token, access_expires_at) \
             VALUES (gen_random_uuid(), $1, 'trigger', '{}'::jsonb, now())",
                [owner.into()],
            ))
            .await;
    assert!(grant.is_err(), "grants.kind took 'trigger'");
    let delegation =
        w.db.conn
            .execute(sea_orm::Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                "UPDATE runs SET delegation = 'trigger'",
            ))
            .await;
    // No run exists yet; the CHECK is what refuses the value, rows or not.
    let check =
        w.db.conn
            .query_one(sea_orm::Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                "SELECT pg_get_constraintdef(oid) AS def FROM pg_constraint \
             WHERE conrelid = 'runs'::regclass AND pg_get_constraintdef(oid) LIKE '%delegation%'",
            ))
            .await?
            .expect("the delegation CHECK")
            .try_get::<String>("", "def")?;
    assert!(delegation.is_ok());
    assert!(!check.contains("trigger"), "{check}");
    Ok(())
}
