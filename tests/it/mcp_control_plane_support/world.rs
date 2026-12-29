//! The control plane over the command and agent worlds (roadmap Fáze 12): a `control_plane`
//! token for a fresh user holding exactly some claims, and one tool call on bare `/mcp`.

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};
use uuid::Uuid;

use switchyard::store::NewUser;

use crate::nested_support::World;

/// A user holding exactly `perms`, and a `control_plane` token of theirs.
pub async fn token(w: &World, perms: &[&str]) -> Result<(Uuid, String)> {
    let user = w
        .stores
        .user()
        .create(NewUser {
            email: format!("{}@example.com", Uuid::new_v4()),
            password: switchyard::secret::Secret::for_tests("correct horse battery staple"),
            perms: perms.iter().map(|p| (*p).to_owned()).collect(),
        })
        .await?;
    let minted = w
        .stores
        .service_token()
        .mint(user.id, "author".to_owned(), None, Default::default(), true)
        .await?;
    Ok((user.id, minted.plaintext))
}

/// `tools/call` of `tool` on bare `/mcp`: `(isError, the result's JSON)`.
pub async fn call(w: &World, token: &str, tool: &str, args: Value) -> (bool, Value) {
    let raw = rpc(
        w,
        token,
        "tools/call",
        json!({"name": tool, "arguments": args}),
    )
    .await;
    let text = raw["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{tool}: no text content in {raw:?}"));
    let value = serde_json::from_str(text).unwrap_or_else(|_| json!(text));
    (raw["result"]["isError"] == json!(true), value)
}

/// A JSON-RPC request on bare `/mcp`; the whole response.
pub async fn rpc(w: &World, token: &str, method: &str, params: Value) -> Value {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    let (status, value) = w
        .json(Method::POST, "/mcp", Some(token), None, Some(body))
        .await;
    assert_eq!(status, StatusCode::OK, "{value:?}");
    value
}
