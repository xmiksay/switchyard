//! axum's extractor rejections (a body that does not deserialize, a bad path or query) answer
//! plain text, which the SPA cannot show — it reads `{"error": …}`. This layer re-wraps them in
//! that shape, so `env.VERSION must be a string — quote it: "2"` reaches the author's form
//! instead of a bare "Unprocessable Entity". `401` stays as it is (`Caller`'s own rejection).

use axum::Json;
use axum::body::{Body, to_bytes};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::http::redact_message;

/// A rejection's text is serde's message plus a position: never near this.
const MAX_TEXT: usize = 64 * 1024;

pub(super) async fn json_rejections(res: Response) -> Response {
    if !is_rejection(&res) {
        return res;
    }
    let (parts, body) = res.into_parts();
    match to_bytes(body, MAX_TEXT).await {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes);
            let error = redact_message(text.trim());
            (parts.status, Json(json!({ "error": error }))).into_response()
        }
        Err(_) => Response::from_parts(parts, Body::empty()),
    }
}

fn is_rejection(res: &Response) -> bool {
    let status = res.status();
    let rejected = [
        StatusCode::BAD_REQUEST,
        StatusCode::PAYLOAD_TOO_LARGE,
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        StatusCode::UNPROCESSABLE_ENTITY,
    ];
    let plain = res
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("text/plain"));
    rejected.contains(&status) && plain
}
