//! `/api/tags[/{slug}]` — the tag store (issue #53). Every member reads it (the forms offer its
//! tags, the lists colour them); only `admin` creates, changes and deletes a tag, at once (not
//! versioned). Deleting a tag blocks nothing: its assignments go with it. Which tags an object
//! carries is [`super::object_tags`].

use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use crate::authz::{self, Denied};
use crate::model::{Slug, TagColor, TagDef};
use crate::server::state::AppState;
use crate::store::StoreError;

use super::convert::parse_slug;
use super::list_page::{Listed, apply};
use super::list_query::{ListQuery, Page};
use super::{ApiError, Caller};

const MAX_NAME: usize = 64;
const MAX_DESCRIPTION: usize = 1000;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/tags", get(list).post(create))
        .route("/tags/{slug}", get(get_one).put(update).delete(remove))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TagView {
    pub slug: String,
    pub name: String,
    pub description: String,
    /// `#rrggbb` background; `null` is the UI's default colour.
    pub color: Option<String>,
}

/// A tag's editable fields, as a merge: an omitted field keeps its value (a create: the
/// default), an explicit `null` clears it — `name` back to the slug, `description` empty,
/// `color` the UI's default.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TagBody {
    #[serde(default, deserialize_with = "present")]
    pub name: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    pub description: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    pub color: Option<Option<String>>,
}

/// A field that is there, `null` included: `Some(None)` for `null`, `None` (the serde default)
/// only when absent.
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

#[derive(Debug, Clone, Deserialize)]
pub struct TagCreate {
    pub slug: String,
    #[serde(flatten)]
    pub body: TagBody,
}

fn view(t: TagDef) -> TagView {
    TagView {
        slug: t.slug.into_string(),
        name: t.name,
        description: t.description,
        color: t.color.map(|c| c.as_str().to_owned()),
    }
}

/// `body` over `base` (the tag as stored; `None` for a create).
fn to_def(slug: Slug, body: TagBody, base: Option<&TagDef>) -> Result<TagDef, ApiError> {
    let name = body
        .name
        .unwrap_or_else(|| base.map(|b| b.name.clone()))
        .map(|n| n.trim().to_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| slug.as_str().to_owned());
    let description = body
        .description
        .unwrap_or_else(|| base.map(|b| b.description.clone()))
        .unwrap_or_default();
    if name.chars().count() > MAX_NAME {
        return Err(ApiError::BadRequest(format!(
            "name is longer than {MAX_NAME} characters"
        )));
    }
    if description.chars().count() > MAX_DESCRIPTION {
        return Err(ApiError::BadRequest(format!(
            "description is longer than {MAX_DESCRIPTION} characters"
        )));
    }
    let color = match body.color {
        None => base.and_then(|b| b.color.clone()),
        Some(c) => c
            .filter(|c| !c.is_empty())
            .map(|c| c.parse::<TagColor>())
            .transpose()
            .map_err(|e| ApiError::BadRequest(e.to_string()))?,
    };
    Ok(TagDef {
        slug,
        name,
        description,
        color,
    })
}

fn manage(caller: &Caller) -> Result<(), ApiError> {
    authz::can_manage_tags(&caller.principal).map_err(|d| match d {
        Denied::Forbidden => ApiError::Forbidden("only an admin may change tags".into()),
        Denied::NotFound => ApiError::NotFound("not found".into()),
    })
}

fn not_found(slug: &str) -> ApiError {
    ApiError::NotFound(format!("tag {slug:?} not found"))
}

fn store_err(slug: &str) -> impl Fn(StoreError) -> ApiError + '_ {
    move |e| match e {
        StoreError::NotFound => not_found(slug),
        StoreError::Conflict(m) => ApiError::Conflict(m),
        other => ApiError::from_store(other),
    }
}

// The functions below are shared with the MCP control plane's `tag.*` tools.

pub(crate) async fn list_all(state: &AppState, q: &ListQuery) -> Result<Page<TagView>, ApiError> {
    let tags = state
        .stores()
        .tag()
        .list()
        .await
        .map_err(ApiError::from_store)?;
    Ok(apply(q, tags.into_iter().map(view).collect()))
}

pub(crate) async fn create_as(
    state: &AppState,
    caller: &Caller,
    req: TagCreate,
) -> Result<TagView, ApiError> {
    manage(caller)?;
    let slug = parse_slug(&req.slug).map_err(ApiError::BadRequest)?;
    let def = to_def(slug, req.body, None)?;
    state
        .stores()
        .tag()
        .create(&def)
        .await
        .map_err(store_err(&req.slug))?;
    Ok(view(def))
}

pub(crate) async fn update_as(
    state: &AppState,
    caller: &Caller,
    slug: &str,
    body: TagBody,
) -> Result<TagView, ApiError> {
    manage(caller)?;
    let parsed = parse_slug(slug).map_err(|_| not_found(slug))?;
    let def = state
        .stores()
        .tag()
        .update_with(&parsed, |base| to_def(base.slug.clone(), body, Some(&base)))
        .await
        .map_err(store_err(slug))??;
    Ok(view(def))
}

pub(crate) async fn delete_as(
    state: &AppState,
    caller: &Caller,
    slug: &str,
) -> Result<(), ApiError> {
    manage(caller)?;
    let parsed = parse_slug(slug).map_err(|_| not_found(slug))?;
    state
        .stores()
        .tag()
        .delete(&parsed)
        .await
        .map_err(store_err(slug))
}

async fn list(
    State(state): State<AppState>,
    _caller: Caller,
    RawQuery(raw): RawQuery,
) -> Result<Json<Page<TagView>>, ApiError> {
    let q = ListQuery::from_raw(&TagView::SPEC, raw.as_deref())?;
    Ok(Json(list_all(&state, &q).await?))
}

async fn get_one(
    State(state): State<AppState>,
    _caller: Caller,
    Path(slug): Path<String>,
) -> Result<Json<TagView>, ApiError> {
    let parsed = parse_slug(&slug).map_err(|_| not_found(&slug))?;
    let tag = state
        .stores()
        .tag()
        .get(&parsed)
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(|| not_found(&slug))?;
    Ok(Json(view(tag)))
}

async fn create(
    State(state): State<AppState>,
    caller: Caller,
    Json(req): Json<TagCreate>,
) -> Result<(StatusCode, Json<TagView>), ApiError> {
    Ok((
        StatusCode::CREATED,
        Json(create_as(&state, &caller, req).await?),
    ))
}

async fn update(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
    Json(body): Json<TagBody>,
) -> Result<Json<TagView>, ApiError> {
    Ok(Json(update_as(&state, &caller, &slug, body).await?))
}

async fn remove(
    State(state): State<AppState>,
    caller: Caller,
    Path(slug): Path<String>,
) -> Result<StatusCode, ApiError> {
    delete_as(&state, &caller, &slug).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slug(s: &str) -> Slug {
        s.parse().unwrap()
    }

    #[test]
    fn name_defaults_to_the_slug_and_color_is_normalized() {
        let def = to_def(
            slug("prod"),
            TagBody {
                name: Some(Some("  ".into())),
                description: None,
                color: Some(Some("#FFAA00".into())),
            },
            None,
        )
        .unwrap();
        assert_eq!(def.name, "prod");
        assert_eq!(def.description, "");
        assert_eq!(def.color.unwrap().as_str(), "#ffaa00");
    }

    #[test]
    fn a_bad_color_or_an_overlong_name_is_refused() {
        let bad_color = TagBody {
            color: Some(Some("red".into())),
            ..Default::default()
        };
        assert!(matches!(
            to_def(slug("x"), bad_color, None),
            Err(ApiError::BadRequest(_))
        ));
        let long = TagBody {
            name: Some(Some("n".repeat(MAX_NAME + 1))),
            ..Default::default()
        };
        assert!(matches!(
            to_def(slug("x"), long, None),
            Err(ApiError::BadRequest(_))
        ));
    }

    #[test]
    fn an_update_merges_omitted_fields_and_null_clears() {
        let base = TagDef {
            slug: slug("prod"),
            name: "Production".into(),
            description: "live".into(),
            color: Some("#112233".parse().unwrap()),
        };
        let body: TagBody = serde_json::from_str(r#"{"description":"changed"}"#).unwrap();
        let def = to_def(slug("prod"), body, Some(&base)).unwrap();
        assert_eq!(
            (def.name.as_str(), def.description.as_str()),
            ("Production", "changed")
        );
        assert_eq!(def.color.unwrap().as_str(), "#112233");

        let body: TagBody =
            serde_json::from_str(r#"{"name":null,"description":null,"color":null}"#).unwrap();
        let def = to_def(slug("prod"), body, Some(&base)).unwrap();
        assert_eq!((def.name.as_str(), def.description.as_str()), ("prod", ""));
        assert!(def.color.is_none());
    }
}
