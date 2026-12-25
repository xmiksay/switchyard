//! A hand-driven protocol client (roadmap Fáze 6) for the negative cases: it speaks frames
//! exactly as told, so a test can take a lease and stop heartbeating, send another runner's
//! lease, or connect twice. Plus the world of those tests: command `held` on endpoint `raws`.
//!
//! It pings every 200 ms in the background: the server closes a connection silent for a lease TTL
//! (1 s here), and a slow test step under load must not end it. A ping is no frame — leases are
//! still renewed only by a `heartbeat` the test sends.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use futures::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use axum::http::{Method, StatusCode};
use uuid::Uuid;

use switchyard::model::{Access, EndpointItem, Scope};
use switchyard::runner::protocol::{JobResult, RunnerFrame, ServerFrame, StreamResult};

use super::{command, world_runner};
use crate::common::versions;
use crate::nested_support::{World, endpoint, slug};

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

pub struct Raw {
    sink: Arc<tokio::sync::Mutex<futures::stream::SplitSink<Ws, Message>>>,
    stream: futures::stream::SplitStream<Ws>,
    pinger: tokio::task::JoinHandle<()>,
}

impl Drop for Raw {
    fn drop(&mut self) {
        self.pinger.abort();
    }
}

/// The HTTP status of a refused upgrade, or `None` when it upgraded.
pub async fn refused_status(addr: SocketAddr, token: &str) -> Option<u16> {
    match connect_ws(addr, token).await {
        Ok(_) => None,
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => Some(resp.status().as_u16()),
        Err(_) => Some(0),
    }
}

async fn connect_ws(
    addr: SocketAddr,
    token: &str,
) -> Result<Ws, tokio_tungstenite::tungstenite::Error> {
    let mut req = format!("ws://{addr}/runner/connect").into_client_request()?;
    req.headers_mut().insert(
        http::header::AUTHORIZATION,
        format!("Bearer {token}").parse().expect("header value"),
    );
    Ok(tokio_tungstenite::connect_async(req).await?.0)
}

impl Raw {
    /// Connects and says `hello` (protocol 1, capacity 4); returns the client and the reply.
    pub async fn hello(
        addr: SocketAddr,
        token: &str,
        protocol: u32,
    ) -> Result<(Self, ServerFrame)> {
        let ws = connect_ws(addr, token).await.context("connecting")?;
        let (sink, stream) = ws.split();
        let sink = Arc::new(tokio::sync::Mutex::new(sink));
        let pings = Arc::clone(&sink);
        let pinger = tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(200)).await;
                if pings
                    .lock()
                    .await
                    .send(Message::Ping(Vec::new().into()))
                    .await
                    .is_err()
                {
                    return;
                }
            }
        });
        let mut raw = Raw {
            sink,
            stream,
            pinger,
        };
        raw.send(&RunnerFrame::Hello {
            protocol,
            runner_version: "test".into(),
            hostname: "raw".into(),
            capacity: 4,
            leases: Default::default(),
        })
        .await?;
        let reply = raw.recv().await?;
        Ok((raw, reply))
    }

    pub async fn send(&mut self, frame: &RunnerFrame) -> Result<()> {
        self.sink
            .lock()
            .await
            .send(Message::Text(serde_json::to_string(frame)?.into()))
            .await?;
        Ok(())
    }

    /// The next frame (5 s at most); an error when the server closed.
    pub async fn recv(&mut self) -> Result<ServerFrame> {
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(5), self.stream.next())
                .await
                .context("no frame within 5 s")?;
            match msg {
                Some(Ok(Message::Text(t))) => return Ok(serde_json::from_str(&t)?),
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                Some(Ok(other)) => bail!("closed: {other:?}"),
                Some(Err(e)) => bail!("broken: {e}"),
                None => bail!("closed"),
            }
        }
    }

    /// Frames until one matches `want` (5 s each).
    pub async fn until(&mut self, want: impl Fn(&ServerFrame) -> bool) -> Result<ServerFrame> {
        loop {
            let f = self.recv().await?;
            if want(&f) {
                return Ok(f);
            }
        }
    }
}

/// The world with command `held` (labels `raw`) on endpoint `raws`; returns a caller token.
pub async fn raw_world() -> Result<Option<(World, SocketAddr, String)>> {
    let Some((w, addr)) = world_runner(None, &[]).await? else {
        return Ok(None);
    };
    let mut held = command("held", &["true"], Vec::new());
    held.runner.labels = ["raw".to_owned()].into();
    let mut ep = endpoint(
        Scope::Space,
        "raws",
        vec![EndpointItem::Command(slug("held"))],
    );
    ep.write_ceiling = Access::Write;
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::command(&held), versions::endpoint(&ep)],
    )
    .await?;
    let (_, token) = w.user_token(&["member", "endpoint.raws.call"]).await?;
    Ok(Some((w, addr, token)))
}

pub async fn start_held(w: &World, token: &str) -> String {
    let (status, body) = w
        .json(
            Method::POST,
            "/api/v1/raws/held?wait=0",
            Some(token),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body:?}");
    body["run_id"].as_str().unwrap_or_default().to_owned()
}

pub async fn take_lease(raw: &mut Raw) -> Result<Uuid> {
    match raw
        .until(|f| matches!(f, ServerFrame::Lease { .. }))
        .await?
    {
        ServerFrame::Lease { lease, .. } => Ok(lease),
        other => bail!("{other:?}"),
    }
}

pub fn exited(stdout: &str) -> JobResult {
    let s = |t: &str| StreamResult {
        text: t.into(),
        bytes: t.len() as u64,
        truncated: false,
    };
    JobResult::Exited {
        exit_code: Some(0),
        signal: None,
        timed_out: false,
        duration_ms: 1,
        queued_ms: 0,
        stdout: s(stdout),
        stderr: s(""),
        // The value of a raw run: its stdout as a JSON string in `$SY_RESULT`.
        result: Some(s(&serde_json::to_string(stdout).unwrap_or_default())),
        state: None,
        agent: None,
    }
}
