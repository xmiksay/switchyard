//! Space services, api_calls, scripts and endpoints through their versions (roadmap 2c): reads
//! show the pending version over the approved one, writes propose drafts. The resource modules
//! branch here when the scope is the space; the MCP control plane reaches it through them.

use axum::http::StatusCode;

use crate::model::{ObjectKind, Slug};
use crate::pack::{PackApiCall, PackCommand, PackEndpoint, PackScript, PackService};
use crate::server::state::AppState;
use crate::versioning::content::{Content, ServiceContent};
use crate::versioning::{DraftChange, ObjectVersions};

use super::access::ScopeView;
use super::convert::parse_slug;
use super::drafts::{self, ensure_new, existing, objects, shown_content};
use super::dto::{ApiCallView, CommandView, EndpointView, ScriptView, ServiceView};
use super::{ApiError, Caller};

fn slug_of(s: &str) -> Result<Slug, ApiError> {
    parse_slug(s).map_err(ApiError::BadRequest)
}

/// Every space object of `kind` that is shown (not only a pending tombstone of a new object).
pub(super) async fn shown_all(
    state: &AppState,
    kind: ObjectKind,
) -> Result<Vec<(Slug, ObjectVersions, Content)>, ApiError> {
    let mut out = Vec::new();
    for (slug, o) in objects(state, kind).await? {
        if let Some(c) = shown_content(&o)? {
            out.push((slug, o, c));
        }
    }
    Ok(out)
}

pub(super) async fn shown_one(
    state: &AppState,
    kind: ObjectKind,
    slug: &str,
) -> Result<(ObjectVersions, Content), ApiError> {
    let o = drafts::object(state, kind, &slug_of(slug)?).await?;
    let c = shown_content(&o)?
        .ok_or_else(|| ApiError::NotFound(format!("{kind} {slug:?} not found")))?;
    Ok((o, c))
}

/// Proposes `content` for `slug`, then reads the object back as the view shows it.
pub(super) async fn put(
    state: &AppState,
    caller: &Caller,
    slug: &Slug,
    content: Content,
    create: bool,
) -> Result<(ObjectVersions, Content), ApiError> {
    let kind = content.kind();
    if create {
        ensure_new(state, kind, slug).await?;
    } else {
        existing(state, kind, slug).await?;
    }
    drafts::propose(
        state,
        caller,
        vec![DraftChange::upsert(slug.clone(), content)],
    )
    .await?;
    shown_one(state, kind, slug.as_str()).await
}

/// A tombstone (or the withdrawal of a never-approved draft); `202 Accepted` — it takes effect
/// on approval.
pub(crate) async fn delete(
    state: &AppState,
    caller: &Caller,
    kind: ObjectKind,
    slug: &str,
) -> Result<StatusCode, ApiError> {
    let slug = slug_of(slug)?;
    existing(state, kind, &slug).await?;
    drafts::propose(state, caller, vec![DraftChange::Delete { kind, slug }]).await?;
    Ok(StatusCode::ACCEPTED)
}

fn service_view(slug: &Slug, o: &ObjectVersions, c: Content) -> Option<ServiceView> {
    match c {
        Content::Service(c) => Some(ServiceView {
            slug: slug.as_str().to_owned(),
            scope: ScopeView::space(o),
            def: c.service,
        }),
        _ => None,
    }
}

pub(crate) async fn list_services(state: &AppState) -> Result<Vec<ServiceView>, ApiError> {
    Ok(shown_all(state, ObjectKind::Service)
        .await?
        .into_iter()
        .filter_map(|(s, o, c)| service_view(&s, &o, c))
        .collect())
}

pub(crate) async fn get_service(state: &AppState, slug: &str) -> Result<ServiceView, ApiError> {
    let (o, c) = shown_one(state, ObjectKind::Service, slug).await?;
    service_view(&slug_of(slug)?, &o, c).ok_or(ApiError::Internal)
}

pub(crate) async fn put_service(
    state: &AppState,
    caller: &Caller,
    slug: &str,
    def: PackService,
    create: bool,
) -> Result<ServiceView, ApiError> {
    let slug = slug_of(slug)?;
    let mut content = ServiceContent {
        service: def.clone(),
        api_calls: Default::default(),
    };
    if !create
        && let (_, Content::Service(old)) = existing(state, ObjectKind::Service, &slug).await?
    {
        content.api_calls = old.api_calls;
    }
    let (o, c) = put(state, caller, &slug, Content::Service(content), create).await?;
    service_view(&slug, &o, c).ok_or(ApiError::Internal)
}

fn api_call_views(o: &ObjectVersions, c: Content) -> Vec<ApiCallView> {
    let Content::Service(c) = c else {
        return Vec::new();
    };
    c.api_calls
        .into_iter()
        .map(|(slug, def)| ApiCallView {
            slug,
            scope: ScopeView::space(o),
            def,
        })
        .collect()
}

pub(crate) async fn list_api_calls(state: &AppState) -> Result<Vec<ApiCallView>, ApiError> {
    let mut out: Vec<ApiCallView> = shown_all(state, ObjectKind::Service)
        .await?
        .into_iter()
        .flat_map(|(_, o, c)| api_call_views(&o, c))
        .collect();
    out.sort_by(|a, b| a.slug.cmp(&b.slug));
    Ok(out)
}

pub(crate) async fn get_api_call(state: &AppState, slug: &str) -> Result<ApiCallView, ApiError> {
    let (_, o, c) = drafts::service_of_api_call(state, slug)
        .await?
        .ok_or_else(|| ApiError::NotFound(format!("api_call {slug:?} not found")))?;
    api_call_views(&o, Content::Service(c))
        .into_iter()
        .find(|v| v.slug == slug)
        .ok_or(ApiError::Internal)
}

/// An api_call is a member of its service's version: a change to it is a new service draft.
pub(crate) async fn put_api_call(
    state: &AppState,
    caller: &Caller,
    slug: &str,
    def: PackApiCall,
    create: bool,
) -> Result<ApiCallView, ApiError> {
    slug_of(slug)?;
    let current = drafts::service_of_api_call(state, slug).await?;
    let service = match (&current, create) {
        (Some(_), true) => {
            return Err(ApiError::BadRequest(format!(
                "api_call {slug:?} already exists"
            )));
        }
        (Some((service, ..)), false) if service.as_str() != def.service => {
            return Err(ApiError::BadRequest(
                "cannot move an api_call to a different service via update; delete and \
                 recreate it instead"
                    .to_owned(),
            ));
        }
        (None, false) => return Err(ApiError::NotFound(format!("api_call {slug:?} not found"))),
        _ => slug_of(&def.service)?,
    };
    let (_, content) = existing(state, ObjectKind::Service, &service)
        .await
        .map_err(|_| ApiError::NotFound(format!("service {:?} not found", def.service)))?;
    let Content::Service(mut content) = content else {
        return Err(ApiError::Internal);
    };
    content.api_calls.insert(slug.to_owned(), def);
    put(state, caller, &service, Content::Service(content), false).await?;
    get_api_call(state, slug).await
}

pub(crate) async fn delete_api_call(
    state: &AppState,
    caller: &Caller,
    slug: &str,
) -> Result<StatusCode, ApiError> {
    let (service, _, mut content) = drafts::service_of_api_call(state, slug)
        .await?
        .ok_or_else(|| ApiError::NotFound(format!("api_call {slug:?} not found")))?;
    content.api_calls.remove(slug);
    put(state, caller, &service, Content::Service(content), false).await?;
    Ok(StatusCode::ACCEPTED)
}

fn script_view(slug: &Slug, o: &ObjectVersions, c: Content) -> Option<ScriptView> {
    match c {
        Content::Script(def) => Some(ScriptView {
            slug: slug.as_str().to_owned(),
            scope: ScopeView::space(o),
            def,
        }),
        _ => None,
    }
}

pub(crate) async fn list_scripts(state: &AppState) -> Result<Vec<ScriptView>, ApiError> {
    Ok(shown_all(state, ObjectKind::Script)
        .await?
        .into_iter()
        .filter_map(|(s, o, c)| script_view(&s, &o, c))
        .collect())
}

pub(crate) async fn get_script(state: &AppState, slug: &str) -> Result<ScriptView, ApiError> {
    let (o, c) = shown_one(state, ObjectKind::Script, slug).await?;
    script_view(&slug_of(slug)?, &o, c).ok_or(ApiError::Internal)
}

pub(crate) async fn put_script(
    state: &AppState,
    caller: &Caller,
    slug: &str,
    def: PackScript,
    create: bool,
) -> Result<ScriptView, ApiError> {
    let slug = slug_of(slug)?;
    let (o, c) = put(state, caller, &slug, Content::Script(def), create).await?;
    script_view(&slug, &o, c).ok_or(ApiError::Internal)
}

fn endpoint_view(slug: &Slug, o: &ObjectVersions, c: Content) -> Option<EndpointView> {
    match c {
        Content::Endpoint(def) => Some(EndpointView {
            slug: slug.as_str().to_owned(),
            scope: ScopeView::space(o),
            def,
        }),
        _ => None,
    }
}

pub(crate) async fn list_endpoints(state: &AppState) -> Result<Vec<EndpointView>, ApiError> {
    Ok(shown_all(state, ObjectKind::Endpoint)
        .await?
        .into_iter()
        .filter_map(|(s, o, c)| endpoint_view(&s, &o, c))
        .collect())
}

pub(crate) async fn get_endpoint(state: &AppState, slug: &str) -> Result<EndpointView, ApiError> {
    let (o, c) = shown_one(state, ObjectKind::Endpoint, slug).await?;
    endpoint_view(&slug_of(slug)?, &o, c).ok_or(ApiError::Internal)
}

pub(crate) async fn put_endpoint(
    state: &AppState,
    caller: &Caller,
    slug: &str,
    def: PackEndpoint,
    create: bool,
) -> Result<EndpointView, ApiError> {
    let slug = slug_of(slug)?;
    let (o, c) = put(state, caller, &slug, Content::Endpoint(def), create).await?;
    endpoint_view(&slug, &o, c).ok_or(ApiError::Internal)
}

fn command_view(slug: &Slug, o: &ObjectVersions, c: Content) -> Option<CommandView> {
    match c {
        Content::Command(def) => Some(CommandView {
            slug: slug.as_str().to_owned(),
            scope: ScopeView::space(o),
            def,
        }),
        _ => None,
    }
}

pub(crate) async fn list_commands(state: &AppState) -> Result<Vec<CommandView>, ApiError> {
    Ok(shown_all(state, ObjectKind::Command)
        .await?
        .into_iter()
        .filter_map(|(s, o, c)| command_view(&s, &o, c))
        .collect())
}

pub(crate) async fn get_command(state: &AppState, slug: &str) -> Result<CommandView, ApiError> {
    let (o, c) = shown_one(state, ObjectKind::Command, slug).await?;
    command_view(&slug_of(slug)?, &o, c).ok_or(ApiError::Internal)
}

pub(crate) async fn put_command(
    state: &AppState,
    caller: &Caller,
    slug: &str,
    def: PackCommand,
    create: bool,
) -> Result<CommandView, ApiError> {
    let slug = slug_of(slug)?;
    let (o, c) = put(state, caller, &slug, Content::Command(def), create).await?;
    command_view(&slug, &o, c).ok_or(ApiError::Internal)
}
