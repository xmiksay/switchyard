//! `GET/POST/PUT/DELETE /api/commands[/{slug}]` (roadmap Fáze 4, Fáze 6); the preview and the
//! test run are in `commands_run.rs`.
//!
//! A space command is versioned: every member reads it (drafts too), `editor`/`admin` propose
//! drafts, an approval makes it runnable. A personal command (Fáze 6) is its owner's, written at
//! once, and runs only on the owner's own runners. Every command names its runners
//! (`runner: {labels}`, mandatory): the server never runs a process itself (Rozhodnutí 6/O1).

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};

use crate::model::{ObjectKind, Scope};
use crate::pack::PackCommand;
use crate::server::state::AppState;

use super::access::{self, Kind, ScopeQuery};
use super::convert::parse_slug;
use super::dto::{CommandCreate, CommandView};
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

async fn list(
    State(state): State<AppState>,
    caller: Caller,
    Query(q): Query<ScopeQuery>,
) -> Result<Json<Vec<CommandView>>, ApiError> {
    let mut out = Vec::new();
    for scope in access::visible_scopes(&state, &caller, q.scope).await? {
        if scope.is_space() {
            out.extend(super::space::list_commands(&state).await?);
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
    Ok(Json(out))
}

async fn get_one(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<Json<CommandView>, ApiError> {
    let scope = access::readable(&state, &caller, Kind::Command, &slug).await?;
    if scope.is_space() {
        return Ok(Json(super::space::get_command(&state, &slug).await?));
    }
    Ok(Json(personal_one(&state, scope, &slug).await?))
}

async fn create(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<CommandCreate>,
) -> Result<(StatusCode, Json<CommandView>), ApiError> {
    let scope = access::create_scope(&caller, Kind::Command, body.scope)?;
    let view = if scope.is_space() {
        super::space::put_command(&state, &caller, &body.slug, body.def, true).await?
    } else {
        put_personal(&state, scope, &body.slug, body.def, true).await?
    };
    Ok((StatusCode::CREATED, Json(view)))
}

async fn update(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Json(body): Json<PackCommand>,
) -> Result<Json<CommandView>, ApiError> {
    let scope = access::writable(&state, &caller, Kind::Command, &slug).await?;
    if scope.is_space() {
        return Ok(Json(
            super::space::put_command(&state, &caller, &slug, body, false).await?,
        ));
    }
    Ok(Json(put_personal(&state, scope, &slug, body, false).await?))
}

async fn remove(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<StatusCode, ApiError> {
    let scope = access::writable(&state, &caller, Kind::Command, &slug).await?;
    if scope.is_space() {
        return super::space::delete(&state, &caller, ObjectKind::Command, &slug).await;
    }
    let parsed = parse_slug(&slug).map_err(ApiError::BadRequest)?;
    validate_change(
        &state.stores(),
        scope,
        PendingChange::RemoveCommand(slug.clone()),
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
