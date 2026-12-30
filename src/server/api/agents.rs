//! `GET/POST/PUT/DELETE /api/skills[/{slug}]` and `/api/agents[/{slug}]` (roadmap Fáze 7); an
//! agent's preview and test run are in `agents_run.rs`.
//!
//! Both are packages like a command: a space one is versioned (every member reads it, drafts
//! too; `editor`/`admin` propose; an approval makes it usable), a personal one is its owner's,
//! written at once after the whole-scope pack check. Skills and agents differ only in their spec,
//! so one macro writes both route sets — and the caller functions (`list_visible`, `get_visible`,
//! `create_as`, `update_as`, `delete_as`) the MCP control plane shares (Fáze 12).

use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};

use crate::agent::{AgentDef, AgentSpec, SkillDef, SkillSpec};
use crate::model::{ObjectKind, Scope, ScopeKind, TagKind};
use crate::server::state::AppState;
use crate::versioning::content::Content;

use super::access::{self, Kind, ScopeView};
use super::convert::parse_slug;
use super::dto::{AgentCreate, AgentView, SkillCreate, SkillView};
use super::list_page::{Listed, page_tagged};
use super::list_query::{ListQuery, Page};
use super::object_tags::{Tagged, tag_one};
use super::validate_write::{PendingChange, validate_change};
use super::{ApiError, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/skills", get(skills::list).post(skills::create))
        .route(
            "/skills/{slug}",
            get(skills::get_one)
                .put(skills::update)
                .delete(skills::remove),
        )
        .route("/agents", get(agents::list).post(agents::create))
        .route(
            "/agents/{slug}",
            get(agents::get_one)
                .put(agents::update)
                .delete(agents::remove),
        )
        .route("/agents/{slug}/preview", post(super::agents_run::preview))
        .route("/agents/{slug}/test", post(super::agents_run::test))
}

macro_rules! spec_routes {
    ($module:ident, $kind:ident, $spec:ty, $def:ident, $create:ty, $view:ident, $store:ident,
     $upsert:ident, $remove:ident) => {
        pub(crate) mod $module {
            use super::*;

            fn view(d: &$def) -> $view {
                $view {
                    slug: d.slug.as_str().to_owned(),
                    scope: d.scope.into(),
                    def: d.spec.clone(),
                }
            }

            fn space_view(
                slug: &crate::model::Slug,
                o: &crate::versioning::ObjectVersions,
                c: Content,
            ) -> Option<$view> {
                match c {
                    Content::$kind(def) => Some($view {
                        slug: slug.as_str().to_owned(),
                        scope: ScopeView::space(o),
                        def,
                    }),
                    _ => None,
                }
            }

            async fn put(
                state: &AppState,
                caller: &Caller,
                scope: Scope,
                slug: &str,
                spec: $spec,
                create: bool,
            ) -> Result<$view, ApiError> {
                let parsed = parse_slug(slug).map_err(ApiError::BadRequest)?;
                if scope.is_space() {
                    let (o, c) = super::super::space::put(
                        state,
                        caller,
                        &parsed,
                        Content::$kind(spec),
                        create,
                    )
                    .await?;
                    return space_view(&parsed, &o, c).ok_or(ApiError::Internal);
                }
                validate_change(
                    &state.stores(),
                    scope,
                    PendingChange::$upsert(slug.to_owned(), Box::new(spec.clone())),
                )
                .await
                .map_err(ApiError::Validation)?;
                let d = $def {
                    scope,
                    slug: parsed,
                    spec,
                };
                state
                    .stores()
                    .$store()
                    .put(&d, create)
                    .await
                    .map_err(ApiError::from_store)?;
                Ok(view(&d))
            }

            pub(crate) async fn list_visible(
                state: &AppState,
                caller: &Caller,
                q: &ListQuery,
            ) -> Result<Page<Tagged<$view>>, ApiError> {
                let mut out = Vec::new();
                for scope in access::visible_scopes(state, caller, q.scope_kind()).await? {
                    if scope.is_space() {
                        let all = super::super::space::shown_all(state, ObjectKind::$kind).await?;
                        out.extend(
                            all.into_iter()
                                .filter_map(|(s, o, c)| space_view(&s, &o, c)),
                        );
                    } else {
                        let all = state
                            .stores()
                            .$store()
                            .list_all(scope)
                            .await
                            .map_err(ApiError::from_store)?;
                        out.extend(all.iter().map(view));
                    }
                }
                page_tagged(state, TagKind::$kind, q, out, |v| v.slug.clone()).await
            }

            pub(crate) async fn get_visible(
                state: &AppState,
                caller: &Caller,
                slug: &str,
            ) -> Result<Tagged<$view>, ApiError> {
                let view = get_view(state, caller, slug).await?;
                tag_one(state, TagKind::$kind, view, slug).await
            }

            async fn get_view(
                state: &AppState,
                caller: &Caller,
                slug: &str,
            ) -> Result<$view, ApiError> {
                let scope = access::readable(state, caller, Kind::$kind, slug).await?;
                let parsed = parse_slug(slug).map_err(ApiError::BadRequest)?;
                if scope.is_space() {
                    let (o, c) =
                        super::super::space::shown_one(state, ObjectKind::$kind, slug).await?;
                    return space_view(&parsed, &o, c).ok_or(ApiError::Internal);
                }
                let d = state
                    .stores()
                    .$store()
                    .get(scope, &parsed)
                    .await
                    .map_err(ApiError::from_store)?
                    .ok_or_else(|| ApiError::NotFound(format!("{slug:?} not found")))?;
                Ok(view(&d))
            }

            pub(crate) async fn create_as(
                state: &AppState,
                caller: &Caller,
                scope: ScopeKind,
                slug: &str,
                spec: $spec,
            ) -> Result<$view, ApiError> {
                let scope = access::create_scope(caller, Kind::$kind, scope)?;
                put(state, caller, scope, slug, spec, true).await
            }

            pub(crate) async fn update_as(
                state: &AppState,
                caller: &Caller,
                slug: &str,
                spec: $spec,
            ) -> Result<$view, ApiError> {
                let scope = access::writable(state, caller, Kind::$kind, slug).await?;
                put(state, caller, scope, slug, spec, false).await
            }

            /// `204` (personal, gone) or `202` (space, a deletion draft).
            pub(crate) async fn delete_as(
                state: &AppState,
                caller: &Caller,
                slug: &str,
            ) -> Result<StatusCode, ApiError> {
                let scope = access::writable(state, caller, Kind::$kind, slug).await?;
                if scope.is_space() {
                    return super::super::space::delete(state, caller, ObjectKind::$kind, slug)
                        .await;
                }
                let parsed = parse_slug(slug).map_err(ApiError::BadRequest)?;
                validate_change(
                    &state.stores(),
                    scope,
                    PendingChange::$remove(slug.to_owned()),
                )
                .await
                .map_err(ApiError::Validation)?;
                state
                    .stores()
                    .$store()
                    .delete(scope, &parsed)
                    .await
                    .map_err(ApiError::from_store)?;
                Ok(StatusCode::NO_CONTENT)
            }

            pub(crate) async fn list(
                State(state): State<AppState>,
                caller: Caller,
                RawQuery(raw): RawQuery,
            ) -> Result<Json<Page<Tagged<$view>>>, ApiError> {
                let q = ListQuery::from_raw(&<$view as Listed>::SPEC, raw.as_deref())?;
                Ok(Json(list_visible(&state, &caller, &q).await?))
            }

            pub(crate) async fn get_one(
                State(state): State<AppState>,
                caller: Caller,
                Path(slug): Path<String>,
            ) -> Result<Json<Tagged<$view>>, ApiError> {
                Ok(Json(get_visible(&state, &caller, &slug).await?))
            }

            pub(crate) async fn create(
                State(state): State<AppState>,
                caller: Caller,
                Json(body): Json<$create>,
            ) -> Result<(StatusCode, Json<$view>), ApiError> {
                let v = create_as(&state, &caller, body.scope, &body.slug, body.def).await?;
                Ok((StatusCode::CREATED, Json(v)))
            }

            pub(crate) async fn update(
                State(state): State<AppState>,
                caller: Caller,
                Path(slug): Path<String>,
                Json(body): Json<$spec>,
            ) -> Result<Json<$view>, ApiError> {
                Ok(Json(update_as(&state, &caller, &slug, body).await?))
            }

            pub(crate) async fn remove(
                State(state): State<AppState>,
                caller: Caller,
                Path(slug): Path<String>,
            ) -> Result<StatusCode, ApiError> {
                delete_as(&state, &caller, &slug).await
            }
        }
    };
}

spec_routes!(
    skills,
    Skill,
    SkillSpec,
    SkillDef,
    SkillCreate,
    SkillView,
    skill,
    UpsertSkill,
    RemoveSkill
);
spec_routes!(
    agents,
    Agent,
    AgentSpec,
    AgentDef,
    AgentCreate,
    AgentView,
    agent,
    UpsertAgent,
    RemoveAgent
);
