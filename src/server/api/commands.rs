//! `GET/POST/PUT/DELETE /api/commands[/{slug}]` (roadmap Fáze 4, Fáze 6); the preview and the
//! test run are in `commands_run.rs`. The handlers are one-liners over the caller functions
//! (`list_visible`, `get_visible`, `create_as`, `update_as`, `delete_as`) the MCP control plane
//! shares (Fáze 12).
//!
//! A space command is versioned: every member reads it (drafts too), `editor`/`admin` propose
//! drafts, an approval makes it runnable. A personal command (Fáze 6) is its owner's, written at
//! once, and runs only on the owner's own runners. Every command names its runners
//! (`runner: {labels}`, mandatory): the server never runs a process itself (Rozhodnutí 6/O1).

use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};

use crate::model::TagKind;
use crate::model::{ObjectKind, Scope, ScopeKind};
use crate::pack::PackCommand;
use crate::server::state::AppState;

use super::access::{self, Kind};
use super::convert::parse_slug;
use super::dto::{CommandCreate, CommandView};
use super::list_page::{Listed, page_tagged};
use super::list_query::{ListQuery, Page};
use super::object_tags::{Tagged, tag_one};
use super::validate_write::{PendingChange, validate_change};
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/commands", get(list).post(create))
        .route("/commands/{slug}", get(get_one).put(update).delete(remove))
        .route(
            "/commands/{slug}/preview",
            post(super::commands_run::preview),
        )
        .route("/commands/{slug}/test", post(super::commands_run::test))
}

fn view(c: &crate::model::CommandDef) -> CommandView {
    CommandView {
        slug: c.slug.as_str().to_owned(),
        scope: c.scope.into(),
        def: crate::pack::convert::command_to_pack(c),
    }
}

async fn personal_one(state: &AppState, scope: Scope, slug: &str) -> Result<CommandView, ApiError> {
    let parsed = parse_slug(slug).map_err(ApiError::BadRequest)?;
    let c = state
        .stores()
        .command()
        .get(scope, &parsed)
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(|| ApiError::NotFound(format!("command {slug:?} not found")))?;
    Ok(view(&c))
}

/// Writes a personal command after the whole-scope pack check.
async fn put_personal(
    state: &AppState,
    scope: Scope,
    slug: &str,
    def: PackCommand,
    create: bool,
) -> Result<CommandView, ApiError> {
    let parsed = parse_slug(slug).map_err(ApiError::BadRequest)?;
    validate_change(
        &state.stores(),
        scope,
        PendingChange::UpsertCommand(slug.to_owned(), def.clone()),
    )
    .await
    .map_err(ApiError::Validation)?;
    let c = crate::pack::convert::command_from_pack(scope, parsed, &def)
        .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    let store = state.stores().command();
    if create {
        store.create(&c).await
    } else {
        store.update(&c).await
    }
    .map_err(ApiError::from_store)?;
    Ok(view(&c))
}

/// Every command the caller may see: the space's (drafts shown) and personal ones.
pub(crate) async fn list_visible(
    state: &AppState,
    caller: &Caller,
    q: &ListQuery,
) -> Result<Page<Tagged<CommandView>>, ApiError> {
    let mut out = Vec::new();
    for scope in access::visible_scopes(state, caller, q.scope_kind()).await? {
        if scope.is_space() {
            out.extend(super::space::list_commands(state).await?);
        } else {
            let all = state
                .stores()
                .command()
                .list_all(scope)
                .await
                .map_err(ApiError::from_store)?;
            out.extend(all.iter().map(view));
        }
    }
    page_tagged(state, TagKind::Command, q, out, |v| v.slug.clone()).await
}

async fn get_view(state: &AppState, caller: &Caller, slug: &str) -> Result<CommandView, ApiError> {
    let scope = access::readable(state, caller, Kind::Command, slug).await?;
    if scope.is_space() {
        return super::space::get_command(state, slug).await;
    }
    personal_one(state, scope, slug).await
}

pub(crate) async fn get_visible(
    state: &AppState,
    caller: &Caller,
    slug: &str,
) -> Result<Tagged<CommandView>, ApiError> {
    let view = get_view(state, caller, slug).await?;
    tag_one(state, TagKind::Command, view, slug).await
}

/// Creates a command: personal at once, a space one as a draft (`editor`/`admin`).
pub(crate) async fn create_as(
    state: &AppState,
    caller: &Caller,
    scope: ScopeKind,
    slug: &str,
    def: PackCommand,
) -> Result<CommandView, ApiError> {
    let scope = access::create_scope(caller, Kind::Command, scope)?;
    refuse_removed_keys(&def)?;
    if scope.is_space() {
        super::space::put_command(state, caller, slug, def, true).await
    } else {
        put_personal(state, scope, slug, def, true).await
    }
}

pub(crate) async fn update_as(
    state: &AppState,
    caller: &Caller,
    slug: &str,
    def: PackCommand,
) -> Result<CommandView, ApiError> {
    let scope = access::writable(state, caller, Kind::Command, slug).await?;
    refuse_removed_keys(&def)?;
    if scope.is_space() {
        return super::space::put_command(state, caller, slug, def, false).await;
    }
    put_personal(state, scope, slug, def, false).await
}

/// A key Fáze 12 removed (`env_from`) is refused, never dropped: a space draft is stored without
/// it, so the pack check after the store would no longer see it.
fn refuse_removed_keys(def: &PackCommand) -> Result<(), ApiError> {
    match def.removed_key() {
        Some(message) => Err(ApiError::Validation(vec![message.to_owned()])),
        None => Ok(()),
    }
}

/// `204` (personal, gone) or `202` (space, a deletion draft).
pub(crate) async fn delete_as(
    state: &AppState,
    caller: &Caller,
    slug: &str,
) -> Result<StatusCode, ApiError> {
    let scope = access::writable(state, caller, Kind::Command, slug).await?;
    if scope.is_space() {
        return super::space::delete(state, caller, ObjectKind::Command, slug).await;
    }
    let parsed = parse_slug(slug).map_err(ApiError::BadRequest)?;
    validate_change(
        &state.stores(),
        scope,
        PendingChange::RemoveCommand(slug.to_owned()),
    )
    .await
    .map_err(ApiError::Validation)?;
    state
        .stores()
        .command()
        .delete(scope, &parsed)
        .await
        .map_err(ApiError::from_store)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(raw): RawQuery,
) -> Result<Json<Page<Tagged<CommandView>>>, ApiError> {
    let q = ListQuery::from_raw(&<CommandView as Listed>::SPEC, raw.as_deref())?;
    Ok(Json(list_visible(&state, &caller, &q).await?))
}

async fn get_one(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<Json<Tagged<CommandView>>, ApiError> {
    Ok(Json(get_visible(&state, &caller, &slug).await?))
}

async fn create(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<CommandCreate>,
) -> Result<(StatusCode, Json<CommandView>), ApiError> {
    let view = create_as(&state, &caller, body.scope, &body.slug, body.def).await?;
    Ok((StatusCode::CREATED, Json(view)))
}

async fn update(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Json(body): Json<PackCommand>,
) -> Result<Json<CommandView>, ApiError> {
    Ok(Json(update_as(&state, &caller, &slug, body).await?))
}

async fn remove(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<StatusCode, ApiError> {
    delete_as(&state, &caller, &slug).await
}
