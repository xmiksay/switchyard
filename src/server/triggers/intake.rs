//! `POST /hooks/{slug}` (roadmap Fáze 3, §5): outside `/api`, reads no cookie and no bearer — a
//! delivery authenticates by its signature or token alone.
//!
//! 1. The hook exists and is enabled — else `404`, the same for unknown and disabled.
//! 2. The body, read up to `min(max_payload_bytes, SY_MAX_REQUEST_BYTES)` (`413`), must be UTF-8
//!    (`415`); JSON when sent as JSON (`400`).
//! 3. Verified over the raw bytes (`401 {"error":"invalid_signature"}`, nothing written, only
//!    the hook and the reason logged).
//! 4. A verified URL handshake (`verify.challenge`, Rozhodnutí 5/O2): `200` with the challenge
//!    as plain text — nothing stored, no run.
//! 5. `max_pending` deliveries already waiting: `503` + `Retry-After`.
//! 6. Stored before answering (dedupe on `(hook, delivery_id)`, and on `(hook, sha256(body))`
//!    when the signature covers no timestamp — Rozhodnutí 3/O5): `202 accepted`, or `200
//!    duplicate` with no new run.

use axum::Json;
use axum::body::{Body, to_bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use serde_json::{Value, json};

use crate::model::{HookDef, Slug};
use crate::server::state::AppState;
use crate::store::NewDelivery;
use crate::trigger::delivery::{
    BodyError, body_fingerprint, challenge_answer, delivery_id, event_type, kept_headers,
    parse_body,
};
use crate::trigger::verify::verify;

/// How long a sender over `max_pending` is asked to wait.
const RETRY_AFTER_SECS: u32 = 60;

fn error(status: StatusCode, code: &str) -> Response {
    (status, Json(json!({"error": code}))).into_response()
}

pub async fn intake(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let not_found = || error(StatusCode::NOT_FOUND, "not_found");
    let hook = match live_hook(&state, &slug).await {
        Ok(Some(hook)) => hook,
        Ok(None) => return not_found(),
        // A sender retries a 5xx; a 404 would make it drop the delivery for good.
        Err(e) => {
            tracing::error!(error = %e, "intake: reading the hook failed");
            return error(StatusCode::INTERNAL_SERVER_ERROR, "internal");
        }
    };
    let limit = usize::try_from(hook.limits.max_payload_bytes)
        .unwrap_or(usize::MAX)
        .min(state.cfg.max_request_bytes);
    let Ok(raw) = to_bytes(body, limit).await else {
        return error(StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large");
    };
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok());
    let body = match parse_body(content_type, &raw) {
        Ok(b) => b,
        Err(BodyError::NotUtf8) => {
            return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported_body");
        }
        Err(BodyError::BadJson) => return error(StatusCode::BAD_REQUEST, "invalid_json"),
    };
    let stores = state.stores();
    let secret = match stores.hook().secret(hook.id).await {
        Ok(Some(s)) => s,
        Ok(None) => return not_found(),
        Err(e) => {
            tracing::error!(error = %e, hook = %hook.slug, "intake: opening the secret failed");
            return error(StatusCode::INTERNAL_SERVER_ERROR, "internal");
        }
    };
    if let Err(reason) = verify(
        &hook.verify,
        secret.expose_for_signature(),
        &headers,
        &raw,
        Utc::now(),
    ) {
        tracing::info!(hook = %hook.slug, %reason, "hook delivery refused");
        return error(StatusCode::UNAUTHORIZED, "invalid_signature");
    }
    if let Some(answer) = challenge_answer(&hook.verify, &body) {
        tracing::info!(hook = %hook.slug, "hook url handshake answered");
        return (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            answer,
        )
            .into_response();
    }
    let deliveries = stores.delivery();
    let id = delivery_id(&hook.verify, &headers, &raw);
    let body_sha256 = body_fingerprint(&hook.verify, &raw);
    // Dedupe before backpressure: a sender re-sending what is already stored must hear
    // `duplicate`, not `503`, or it keeps retrying exactly while the queue is full.
    match deliveries
        .exists(hook.id, &id, body_sha256.as_deref())
        .await
    {
        Ok(true) => return duplicate(&id),
        Ok(false) => {}
        Err(e) => {
            tracing::error!(error = %e, "intake: looking up the delivery id failed");
            return error(StatusCode::INTERNAL_SERVER_ERROR, "internal");
        }
    }
    match deliveries.pending_count(hook.id).await {
        Ok(n) if n >= u64::from(hook.limits.max_pending) => {
            let mut r = error(StatusCode::SERVICE_UNAVAILABLE, "too_many_pending");
            r.headers_mut()
                .insert(header::RETRY_AFTER, RETRY_AFTER_SECS.into());
            return r;
        }
        Ok(_) => {}
        Err(e) => {
            tracing::error!(error = %e, "intake: counting pending deliveries failed");
            return error(StatusCode::INTERNAL_SERVER_ERROR, "internal");
        }
    }
    let kept: Value = kept_headers(&hook.verify, &headers)
        .into_iter()
        .map(|(k, v)| (k, Value::String(v)))
        .collect::<serde_json::Map<_, _>>()
        .into();
    let new = NewDelivery {
        hook_id: hook.id,
        delivery_id: id.clone(),
        event_type: event_type(&hook.verify, &headers, &body),
        headers: kept,
        body,
        body_sha256,
    };
    match deliveries.insert(&new).await {
        Ok(Some(_)) => {
            state.triggers.deliveries.notify_one();
            (
                StatusCode::ACCEPTED,
                Json(json!({"status": "accepted", "delivery_id": id})),
            )
                .into_response()
        }
        Ok(None) => duplicate(&id),
        Err(e) => {
            tracing::error!(error = %e, "intake: storing the delivery failed");
            error(StatusCode::INTERNAL_SERVER_ERROR, "internal")
        }
    }
}

fn duplicate(id: &str) -> Response {
    (
        StatusCode::OK,
        Json(json!({"status": "duplicate", "delivery_id": id})),
    )
        .into_response()
}

/// The enabled hook `slug`; `Ok(None)` for an unknown or disabled one.
async fn live_hook(
    state: &AppState,
    slug: &str,
) -> Result<Option<HookDef>, crate::store::StoreError> {
    let Ok(slug) = slug.parse::<Slug>() else {
        return Ok(None);
    };
    let hook = state.stores().hook().get(&slug).await?;
    Ok(hook.filter(|h| h.enabled))
}
