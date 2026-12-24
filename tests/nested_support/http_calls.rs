//! The world's HTTP side: plain requests, MCP JSON-RPC calls and run polling — split from
//! `mod.rs` to keep it under the line cap.

use std::collections::BTreeSet;
use std::time::Duration;

use anyhow::{Context, Result};
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::World;

impl World {
    pub async fn request(
        &self,
        method: Method,
        path: &str,
        bearer: Option<&str>,
        cookie: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, HeaderMap, String) {
        let mut builder = Request::builder().method(method).uri(path);
        if let Some(t) = bearer {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {t}"));
        }
        if let Some(c) = cookie {
            builder = builder.header(header::COOKIE, c);
        }
        let bytes = match &body {
            Some(v) => {
                builder = builder.header(header::CONTENT_TYPE, "application/json");
                serde_json::to_vec(v).expect("body")
            }
            None => Vec::new(),
        };
        let response = self
            .router
            .clone()
            .oneshot(builder.body(Body::from(bytes)).expect("request"))
            .await
            .expect("router");
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        (
            status,
            headers,
            String::from_utf8_lossy(&bytes).into_owned(),
        )
    }

    /// A JSON request; the body parsed (`Null` when empty or not JSON).
    pub async fn json(
        &self,
        method: Method,
        path: &str,
        bearer: Option<&str>,
        cookie: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let (status, _, text) = self.request(method, path, bearer, cookie, body).await;
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    /// One MCP JSON-RPC call on `/mcp/{endpoint}`.
    pub async fn rpc(&self, token: &str, endpoint: &str, method: &str, params: Value) -> Value {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let (status, value) = self
            .json(
                Method::POST,
                &format!("/mcp/{endpoint}"),
                Some(token),
                None,
                Some(body),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{value:?}");
        value
    }

    /// The tool names `tools/list` shows `token` on `endpoint` (`None`: the endpoint refused).
    pub async fn tools(&self, token: &str, endpoint: &str) -> Option<BTreeSet<String>> {
        let v = self.rpc(token, endpoint, "tools/list", json!({})).await;
        let tools = v["result"]["tools"].as_array()?;
        Some(
            tools
                .iter()
                .filter_map(|t| t["name"].as_str().map(str::to_owned))
                .filter(|n| n != "invoke" && n != "list_tools")
                .collect(),
        )
    }

    /// `tools/call`; the whole JSON-RPC response.
    pub async fn call_tool(&self, token: &str, endpoint: &str, tool: &str, args: Value) -> Value {
        self.rpc(
            token,
            endpoint,
            "tools/call",
            json!({"name": tool, "arguments": args}),
        )
        .await
    }

    /// Polls `/api/v1/runs/{id}` until the run is terminal.
    pub async fn wait_terminal(&self, token: &str, id: &str) -> Result<Value> {
        for _ in 0..100 {
            let (status, run) = self
                .json(
                    Method::GET,
                    &format!("/api/v1/runs/{id}"),
                    Some(token),
                    None,
                    None,
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{run:?}");
            if !matches!(run["status"].as_str(), Some("running" | "queued")) {
                return Ok(run);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        None.context("the run did not end")
    }
}
