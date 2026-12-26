//! Space instances, authorizations and external apps through their versions (roadmap 2c). A
//! credential, client secret or expiry is not versioned (R2c/T7): for an approved object it is
//! written to the live row at once (admin only), for a not-yet-approved one it rides with the
//! draft and is sealed into the row on approval. Revocation stays immediate.

use axum::http::StatusCode;

use crate::model::{Authorization, ObjectKind, Origin, Scope, Slug};
use crate::server::state::AppState;
use crate::versioning::content::{
    AuthorizationContent, Content, ExternalAppContent, InstanceContent,
};
use crate::versioning::{DraftChange, ObjectVersions};

use super::access::ScopeView;
use super::authorizations::{AuthorizationBody, AuthorizationView, from_body as auth_from_body};
use super::convert::{parse_origin, parse_slug};
use super::drafts::{self, ensure_new, existing, objects, shown_content};
use super::external_apps::{ExternalAppBody, ExternalAppView, from_body as app_from_body};
use super::instances::{InstanceBody, InstanceView};
use super::{ApiError, Caller};

fn slug_of(s: &str) -> Result<Slug, ApiError> {
    parse_slug(s).map_err(ApiError::BadRequest)
}

fn instance_view(slug: &Slug, o: &ObjectVersions, c: Content) -> Option<InstanceView> {
    let Content::Instance(i) = c else {
        return None;
    };
    Some(InstanceView {
        slug: slug.as_str().to_owned(),
        scope: ScopeView::space(o),
        broken: false,
        def: InstanceBody {
            service: Some(i.service),
            authorization: i.authorization,
            scopes: i.scopes,
            audience: i.audience,
            bound_origin: Some(i.bound_origin),
        },
    })
}

pub(crate) async fn list_instances(state: &AppState) -> Result<Vec<InstanceView>, ApiError> {
    let mut out = Vec::new();
    for (slug, o) in objects(state, ObjectKind::Instance).await? {
        if let Some(v) = shown_content(&o)?.and_then(|c| instance_view(&slug, &o, c)) {
            out.push(v);
        }
    }
    Ok(out)
}

pub(crate) async fn get_instance(state: &AppState, slug: &str) -> Result<InstanceView, ApiError> {
    let slug = slug_of(slug)?;
    let o = drafts::object(state, ObjectKind::Instance, &slug).await?;
    shown_content(&o)?
        .and_then(|c| instance_view(&slug, &o, c))
        .ok_or_else(|| ApiError::NotFound(format!("instance {:?} not found", slug.as_str())))
}

pub(crate) async fn put_instance(
    state: &AppState,
    caller: &Caller,
    slug: &str,
    body: InstanceBody,
    create: bool,
) -> Result<InstanceView, ApiError> {
    let slug = slug_of(slug)?;
    if create {
        ensure_new(state, ObjectKind::Instance, &slug).await?;
    } else {
        existing(state, ObjectKind::Instance, &slug).await?;
    }
    let service = body
        .service
        .ok_or_else(|| ApiError::BadRequest("an instance needs a service".to_owned()))?;
    let service_slug = slug_of(&service)?;
    let bound_origin = match &body.bound_origin {
        Some(o) => parse_origin(o).map_err(ApiError::BadRequest)?,
        None => match existing(state, ObjectKind::Service, &service_slug).await {
            Ok((_, Content::Service(c))) => crate::pack::convert::parse_url(&c.service.base_url)
                .ok()
                .and_then(|u| Origin::of(&u).ok())
                .ok_or(ApiError::Internal)?,
            Ok(_) => return Err(ApiError::Internal),
            Err(e) => return Err(not_a_space_service(state, caller, &service_slug, e).await),
        },
    };
    let content = InstanceContent {
        service,
        authorization: body.authorization,
        scopes: body.scopes,
        audience: body.audience.filter(|a| !a.is_empty()),
        bound_origin: bound_origin.to_string(),
    };
    drafts::propose(
        state,
        caller,
        vec![DraftChange::upsert(
            slug.clone(),
            Content::Instance(content),
        )],
    )
    .await?;
    get_instance(state, slug.as_str()).await
}

/// A space instance names a space service only (`authz::scope_rules`): the caller's own personal
/// service is a refused reference (`400`), anything else stays "not found".
async fn not_a_space_service(
    state: &AppState,
    caller: &Caller,
    service: &Slug,
    not_found: ApiError,
) -> ApiError {
    match state.stores().service().scope_of(service).await {
        Ok(Some(scope)) if Some(scope) == caller.principal.personal_scope() => {
            ApiError::BadRequest(format!(
                "a space instance cannot use the personal service {:?}",
                service.as_str()
            ))
        }
        _ => not_found,
    }
}

/// The authorization as shown, with the live row's (or the draft's) unversioned data.
async fn authorization_model(
    state: &AppState,
    slug: &Slug,
    o: &ObjectVersions,
) -> Result<Option<Authorization>, ApiError> {
    let Some(Content::Authorization(c)) = shown_content(o)? else {
        return Ok(None);
    };
    let mut model = c.to_model(slug).map_err(|_| ApiError::Internal)?;
    let stores = state.stores();
    if let Some(live) = stores
        .authorization()
        .get(Scope::Space, slug)
        .await
        .map_err(ApiError::from_store)?
    {
        model.credential = live.credential;
        model.expires_at = live.expires_at;
        model.revoked_at = live.revoked_at;
    } else if let Some(p) = &o.pending {
        let (secret, expires_at) = stores
            .version()
            .sidecar(p.id)
            .await
            .map_err(ApiError::from_store)?;
        model.credential = secret;
        model.expires_at = expires_at;
    }
    Ok(Some(model))
}

fn with_draft(mut view: AuthorizationView, o: &ObjectVersions) -> AuthorizationView {
    view.scope = ScopeView::space(o);
    view
}

pub(crate) async fn list_authorizations(
    state: &AppState,
) -> Result<Vec<AuthorizationView>, ApiError> {
    let mut out = Vec::new();
    for (slug, o) in objects(state, ObjectKind::Authorization).await? {
        if let Some(a) = authorization_model(state, &slug, &o).await? {
            out.push(with_draft(super::authorizations::to_view(&a), &o));
        }
    }
    Ok(out)
}

pub(crate) async fn get_authorization(
    state: &AppState,
    slug: &str,
) -> Result<AuthorizationView, ApiError> {
    let slug = slug_of(slug)?;
    let o = drafts::object(state, ObjectKind::Authorization, &slug).await?;
    let a = authorization_model(state, &slug, &o)
        .await?
        .ok_or_else(|| {
            ApiError::NotFound(format!("authorization {:?} not found", slug.as_str()))
        })?;
    Ok(with_draft(super::authorizations::to_view(&a), &o))
}

pub(crate) async fn put_authorization(
    state: &AppState,
    caller: &Caller,
    slug: &str,
    body: AuthorizationBody,
    create: bool,
) -> Result<AuthorizationView, ApiError> {
    let slug = slug_of(slug)?;
    let mut model = auth_from_body(Scope::Space, slug.clone(), body)?;
    let secret = model.credential.take();
    let o = drafts::object(state, ObjectKind::Authorization, &slug).await?;
    if create {
        ensure_new(state, ObjectKind::Authorization, &slug).await?;
    } else {
        existing(state, ObjectKind::Authorization, &slug).await?;
    }
    let content = Content::Authorization(AuthorizationContent::from_model(&model));
    if o.approved.is_none() {
        let change = DraftChange::Upsert {
            plugin: None,
            slug: slug.clone(),
            content: Box::new(content),
            secret,
            expires_at: model.expires_at,
        };
        drafts::propose(state, caller, vec![change]).await?;
        return get_authorization(state, slug.as_str()).await;
    }
    // R2c/T7: the approved row's credential and expiry change now — but only once the proposal was
    // accepted, so a refused request leaves the live credential as it was.
    drafts::propose(
        state,
        caller,
        vec![DraftChange::upsert(slug.clone(), content)],
    )
    .await?;
    let id = state
        .stores()
        .authorization()
        .set_credential(Scope::Space, &slug, secret.as_ref(), model.expires_at)
        .await
        .map_err(ApiError::from_store)?;
    state.tokens.purge_authorization(id);
    get_authorization(state, slug.as_str()).await
}

fn app_view(
    slug: &Slug,
    o: &ObjectVersions,
    c: ExternalAppContent,
    has_secret: bool,
) -> Result<ExternalAppView, ApiError> {
    let model = c.to_model(slug).map_err(|_| ApiError::Internal)?;
    let mut view = super::external_apps::to_view(&model);
    view.scope = ScopeView::space(o);
    view.has_client_secret = has_secret;
    Ok(view)
}

async fn app_has_secret(
    state: &AppState,
    slug: &Slug,
    o: &ObjectVersions,
) -> Result<bool, ApiError> {
    if o.approved.is_some() {
        return Ok(state
            .stores()
            .external_app()
            .get(Scope::Space, slug)
            .await
            .map_err(ApiError::from_store)?
            .is_some_and(|a| a.client_secret.is_some()));
    }
    Ok(o.pending.as_ref().is_some_and(|p| p.has_sealed))
}

pub(crate) async fn list_external_apps(state: &AppState) -> Result<Vec<ExternalAppView>, ApiError> {
    let mut out = Vec::new();
    for (slug, o) in objects(state, ObjectKind::ExternalApp).await? {
        if let Some(Content::ExternalApp(c)) = shown_content(&o)? {
            let has = app_has_secret(state, &slug, &o).await?;
            out.push(app_view(&slug, &o, c, has)?);
        }
    }
    Ok(out)
}

pub(crate) async fn get_external_app(
    state: &AppState,
    slug: &str,
) -> Result<ExternalAppView, ApiError> {
    let slug = slug_of(slug)?;
    let o = drafts::object(state, ObjectKind::ExternalApp, &slug).await?;
    match shown_content(&o)? {
        Some(Content::ExternalApp(c)) => {
            let has = app_has_secret(state, &slug, &o).await?;
            app_view(&slug, &o, c, has)
        }
        _ => Err(ApiError::NotFound(format!(
            "external app {:?} not found",
            slug.as_str()
        ))),
    }
}

pub(crate) async fn put_external_app(
    state: &AppState,
    caller: &Caller,
    slug: &str,
    body: ExternalAppBody,
    create: bool,
) -> Result<ExternalAppView, ApiError> {
    let slug = slug_of(slug)?;
    let app = app_from_body(Scope::Space, slug.clone(), body)?;
    let o = drafts::object(state, ObjectKind::ExternalApp, &slug).await?;
    if create {
        ensure_new(state, ObjectKind::ExternalApp, &slug).await?;
    } else {
        existing(state, ObjectKind::ExternalApp, &slug).await?;
    }
    let content = Content::ExternalApp(ExternalAppContent::from_model(&app));
    if o.approved.is_none() {
        let change = DraftChange::Upsert {
            plugin: None,
            slug: slug.clone(),
            content: Box::new(content),
            secret: app.client_secret.clone(),
            expires_at: None,
        };
        drafts::propose(state, caller, vec![change]).await?;
        return get_external_app(state, slug.as_str()).await;
    }
    // R2c/T7, as for authorizations: the live secret changes only after the proposal was accepted.
    drafts::propose(
        state,
        caller,
        vec![DraftChange::upsert(slug.clone(), content)],
    )
    .await?;
    if let Some(secret) = &app.client_secret {
        state
            .stores()
            .external_app()
            .set_client_secret(Scope::Space, &slug, secret)
            .await
            .map_err(ApiError::from_store)?;
        // Tokens minted with the old secret must not outlive the change.
        state.tokens.clear();
    }
    get_external_app(state, slug.as_str()).await
}

/// A space object's deletion is a draft; `202 Accepted`.
pub(crate) async fn delete(
    state: &AppState,
    caller: &Caller,
    kind: ObjectKind,
    slug: &str,
) -> Result<StatusCode, ApiError> {
    super::space::delete(state, caller, kind, slug).await
}
