//! A space for the command tests (Fáze 4, run on runners since Fáze 6): the 2d world
//! (`nested_support`) plus a space `token` authorization `tok` (credential [`TOKEN`]) and its
//! instance `tok-inst` over `svc`, and, all approved, every command selecting `runner: {labels:
//! [test]}`:
//!
//! - command `echo-tok` — prints `out:<$TOKEN>:<$msg>` to stdout and `err:<$TOKEN>` to stderr
//!   (`msg` required, `[a-z ]+`); its stdout with the `$ <line>` echo is [`echo_tok_stdout`];
//! - command `fail` — exits 3 after printing `bad`;
//! - command `sleepy` — `sleep 30`, `max_duration` 3 s;
//! - endpoint `cmds` (write ceiling) listing all three;
//! - script `uses-cmd` with `commands: [echo-tok]`, returning `command("echo-tok", #{msg})`.
//!
//! The world is served on a loopback port and a real runner daemon (`runner.rs`, space runner
//! `test-runner` with label `test`) runs the commands through the built `switchyard` (the
//! `__exec` shim) in a working directory under the target directory.

pub mod raw;
pub mod runner;

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::time::Duration;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use switchyard::model::{
    Access, CommandDef, CommandParam, EndpointItem, Param, ParamLocation, ParamType,
    RunnerSelector, Scope,
};

use crate::common::versions;
use crate::nested_support::{self, World, endpoint, slug};
use crate::trigger_support::script;

pub const TOKEN: &str = "tok-SECRET-0123456789";

pub fn param(name: &str, required: bool) -> CommandParam {
    CommandParam {
        param: Param {
            name: name.to_owned(),
            location: ParamLocation::Local,
            ty: ParamType::String,
            required,
            default: None,
            fixed: None,
            enum_values: None,
            description: None,
            position: 0,
        },
        pattern: None,
    }
}

pub fn command(name: &str, script: &[&str], params: Vec<CommandParam>) -> CommandDef {
    CommandDef {
        access: switchyard::model::Access::Write,
        scope: Scope::Space,
        slug: slug(name),
        description: None,
        script: script.iter().map(|s| (*s).to_owned()).collect(),
        params,
        env: BTreeMap::new(),
        vars: BTreeSet::new(),
        runner: RunnerSelector {
            labels: BTreeSet::from(["test".to_owned()]),
            image: None,
        },
        max_duration: Duration::from_secs(20),
        queue_ttl: Duration::from_secs(10),
        max_output_bytes: 4096,
        setup: Vec::new(),
        output_schema: serde_json::json!({}),
        state: Default::default(),
    }
}

pub fn echo_tok() -> CommandDef {
    let mut msg = param("msg", true);
    msg.pattern = Some("[a-z ]+".into());
    let mut c = command(
        "echo-tok",
        &[
            "printf 'out:%s:%s' \"$TOKEN\" \"$msg\"",
            "printf 'err:%s' \"$TOKEN\" >&2",
            "printf '{\"msg\":\"%s\",\"tok\":\"%s\"}' \"$msg\" \"$TOKEN\" > \"$SY_RESULT\"",
        ],
        vec![msg],
    );
    c.output_schema = serde_json::json!({
        "type": "object",
        "required": ["msg"],
        "properties": {"msg": {"type": "string"}, "tok": {"type": "string"}},
    });
    c.vars.insert("TOKEN".into());
    c.env.insert("GREETING".into(), "hello".into());
    c
}

/// The world with commands; `max_concurrent` is the runner's capacity.
/// `echo-tok`'s stdout for `msg`: every script line echoed as `$ <line>` (no value in it),
/// interleaved with the output — `printf` ends no line, so the next echo follows on the same one.
pub fn echo_tok_stdout(msg: &str) -> String {
    format!(
        "$ printf 'out:%s:%s' \"$TOKEN\" \"$msg\"\nout:***:{msg}$ printf 'err:%s' \"$TOKEN\" >&2\n\
         $ printf '{{\"msg\":\"%s\",\"tok\":\"%s\"}}' \"$msg\" \"$TOKEN\" > \"$SY_RESULT\"\n"
    )
}

/// `echo-tok`'s result for `msg`: the credential masked.
pub fn echo_tok_value(msg: &str) -> serde_json::Value {
    serde_json::json!({"msg": msg, "tok": "***"})
}

pub async fn world_with(max_concurrent: usize) -> Result<World> {
    world_env(max_concurrent, &[]).await
}

/// [`world_with`] over a config overridden by `env` (`nested_support::world`).
pub async fn world_env(max_concurrent: usize, env: &[(&str, &str)]) -> Result<World> {
    Ok(world_runner(Some(max_concurrent), env).await?.0)
}

/// The world served on a loopback port (returned) with — given a capacity — the space runner
/// `test-runner` (label `test`) online for the rest of the test.
pub async fn world_runner(
    capacity: Option<usize>,
    env: &[(&str, &str)],
) -> Result<(World, SocketAddr)> {
    let mut w = nested_support::world(env).await?;
    let addr = runner::serve(&mut w, runner::fast()).await?;

    let cookie = w.admin_cookie.clone();
    let (status, body) = w
        .json(
            Method::POST,
            "/api/authorizations",
            None,
            Some(&cookie),
            Some(json!({"slug": "tok", "scope": "space", "kind": "token", "credential": TOKEN})),
        )
        .await;
    assert!(status.is_success(), "{status} {body:?}");
    let (status, body) = w
        .json(
            Method::POST,
            "/api/instances",
            None,
            Some(&cookie),
            Some(json!({"slug": "tok-inst", "scope": "space", "service": "svc", "authorization": "tok"})),
        )
        .await;
    assert!(status.is_success(), "{status} {body:?}");
    versions::approve_all(&w.stores, w.admin_id).await?;
    // `echo-tok` names the space variable `TOKEN` (Fáze 12).
    w.stores
        .var()
        .set(
            Scope::Space,
            "TOKEN",
            &switchyard::secret::Secret::for_tests(TOKEN),
            Some(w.admin_id),
        )
        .await?;

    let mut sleepy = command("sleepy", &["sleep 30"], Vec::new());
    sleepy.max_duration = Duration::from_secs(3);
    let mut cmds = endpoint(
        Scope::Space,
        "cmds",
        vec![
            EndpointItem::Command(slug("echo-tok")),
            EndpointItem::Command(slug("fail")),
            EndpointItem::Command(slug("sleepy")),
        ],
    );
    cmds.write_ceiling = Access::Write;
    let mut uses = script(
        Scope::Space,
        "uses-cmd",
        r#"match command("echo-tok", #{ msg: msg }).await { Ok(v) => #{ ok: v }, Err(e) => #{ err: e } }"#,
        &[],
        &[],
    );
    uses.commands = BTreeSet::from([slug("echo-tok")]);
    uses.params = vec![param("msg", true).param];
    versions::put(
        &w.stores,
        w.admin_id,
        vec![
            versions::command(&echo_tok()),
            versions::command(&command("fail", &["echo bad", "exit 3"], Vec::new())),
            versions::command(&sleepy),
            versions::endpoint(&cmds),
            versions::script(&uses),
        ],
    )
    .await?;
    if let Some(capacity) = capacity {
        let daemon =
            runner::runner(&w, addr, "test-runner", Scope::Space, &["test"], capacity).await?;
        // Lives as long as the test's runtime: its stop sender is never dropped.
        std::mem::forget(daemon);
    }
    Ok((w, addr))
}

pub async fn world() -> Result<World> {
    world_with(4).await
}

/// `POST /api/commands/{slug}/test` as `cookie`.
pub async fn test_run(w: &World, cookie: &str, slug: &str, args: Value) -> (StatusCode, Value) {
    w.json(
        Method::POST,
        &format!("/api/commands/{slug}/test"),
        None,
        Some(cookie),
        Some(json!({ "args": args })),
    )
    .await
}

/// Every text column of every run and run call, as one string: a secret must be nowhere in it.
pub async fn all_run_text(w: &World) -> Result<String> {
    use sea_orm::{ConnectionTrait, Statement};
    let rows =
        w.db.conn
            .query_all(Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                "SELECT row_to_json(r)::text AS t FROM runs r \
             UNION ALL SELECT row_to_json(c)::text FROM run_calls c \
             UNION ALL SELECT row_to_json(e)::text FROM run_events e",
            ))
            .await?;
    let mut out = String::new();
    for row in rows {
        out.push_str(&row.try_get::<String>("", "t")?);
        out.push('\n');
    }
    Ok(out)
}

/// `GET /api/v1/runs/{id}` with `token` until the run is terminal (or `within` passes).
pub async fn wait_run(w: &World, token: &str, id: &str, within: Duration) -> Value {
    let until = std::time::Instant::now() + within;
    loop {
        let (_, run) = w
            .json(
                Method::GET,
                &format!("/api/v1/runs/{id}"),
                Some(token),
                None,
                None,
            )
            .await;
        let open = matches!(
            run["status"].as_str(),
            Some("queued" | "dispatched" | "running")
        );
        if !open || std::time::Instant::now() > until {
            return run;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
