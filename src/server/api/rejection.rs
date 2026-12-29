//! axum's extractor rejections (a body that does not deserialize, a bad path or query) answer
//! plain text, which the SPA cannot show — it reads `{"error": …}`. This layer re-wraps them in
//! that shape, so `env.VERSION must be a string — quote it: "2"` reaches the author's form
//! instead of a bare "Unprocessable Entity". `401` stays as it is (`Caller`'s own rejection).

use axum::Json;
use axum::body::to_bytes;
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
    let status = res.status();
    // Over the cap (never a real rejection): a fixed message, never the original headers —
    // its `Content-Length` would no longer match.
    let error = match to_bytes(res.into_body(), MAX_TEXT).await {
        Ok(bytes) => redact_message(String::from_utf8_lossy(&bytes).trim()),
        Err(_) => status.canonical_reason().unwrap_or("rejected").to_owned(),
    };
    (status, Json(json!({ "error": error }))).into_response()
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

#[cfg(test)]
mod tests {
    use axum::body::{Body, to_bytes};

    use super::*;

    async fn wrapped(text: String) -> (Response, serde_json::Value) {
        let res = Response::builder()
            .status(StatusCode::UNPROCESSABLE_ENTITY)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .header(header::CONTENT_LENGTH, text.len())
            .body(Body::from(text))
            .unwrap();
        let (parts, body) = json_rejections(res).await.into_parts();
        let bytes = to_bytes(body, usize::MAX).await.unwrap();
        let length = parts.headers.get(header::CONTENT_LENGTH).cloned();
        assert!(length.is_none_or(|l| l.to_str().unwrap() == bytes.len().to_string()));
        let res = Response::from_parts(parts, Body::empty());
        (res, serde_json::from_slice(&bytes).unwrap())
    }

    #[tokio::test]
    async fn a_rejection_is_json_and_an_oversized_one_a_fixed_message() {
        let (res, v) = wrapped("missing field `name`".into()).await;
        assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(v, json!({"error": "missing field `name`"}));
        let (res, v) = wrapped("x".repeat(MAX_TEXT + 1)).await;
        assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(v, json!({"error": "Unprocessable Entity"}));
    }
}
