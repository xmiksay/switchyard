//! `switchyard-runner job` (roadmap Fáze 9) against a hand-written server: it says `hello` with
//! capacity 1 and its token in the header, runs the one lease it gets (masked, through the built
//! shim), exits `Ok` once its `finish` went out; a `cancel` ends it with an error, and a refused
//! token (`401`) is final — no retrying for the 30 s a network that is not up yet gets.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::Result;
use axum::Router;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use uuid::Uuid;

use switchyard::exec::CommandConfig;
use switchyard::runner::daemon::job_mode::{JobConfig, run};
use switchyard::runner::protocol::{JobMain, JobResult, PROTOCOL, RunnerFrame, ServerFrame};

const TOKEN: &str = "sy_job_good";

#[derive(Clone)]
struct Server {
    /// Send `cancel` once the job started.
    cancel: bool,
    frames: mpsc::UnboundedSender<RunnerFrame>,
}

async fn connect(State(s): State<Server>, headers: HeaderMap, ws: WebSocketUpgrade) -> Response {
    let auth = headers.get("authorization").and_then(|v| v.to_str().ok());
    if auth != Some(&format!("Bearer {TOKEN}")) {
        return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    }
    ws.on_upgrade(move |socket| session(s, socket))
}

fn text(frame: &ServerFrame) -> Message {
    Message::Text(serde_json::to_string(frame).unwrap_or_default().into())
}

async fn session(s: Server, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();
    let lease = Uuid::new_v4();
    let mut welcomed = false;
    while let Some(Ok(Message::Text(t))) = stream.next().await {
        let Ok(frame) = serde_json::from_str::<RunnerFrame>(&t) else {
            return;
        };
        let started = matches!(frame, RunnerFrame::Started { .. });
        let _ = s.frames.send(frame.clone());
        if !welcomed {
            welcomed = true;
            let welcome = ServerFrame::Welcome {
                runner_id: Uuid::new_v4(),
                name: "sy-job".into(),
                scope: "space".into(),
                labels: Default::default(),
                heartbeat_ms: 200,
                lease_ttl_ms: 1000,
                max_message_bytes: 1 << 20,
                token_expires_at: None,
                token_ttl_ms: 0,
            };
            let script = if s.cancel {
                "sleep 30"
            } else {
                "echo \"out:$SECRET\""
            };
            let leased = ServerFrame::Lease {
                lease,
                run_id: Uuid::new_v4(),
                name: "boxed".into(),
                setup: Vec::new(),
                main: JobMain::Command {
                    argv: vec!["/bin/sh".into(), "-c".into(), script.into()],
                    env: BTreeMap::from([("SECRET".into(), "hush-123456".into())]),
                    state_file: false,
                },
                mask: ["SECRET".to_owned()].into(),
                max_duration_ms: 10_000,
                max_output_bytes: 4096,
                image: Some("busybox".into()),
            };
            let _ = sink.send(text(&welcome)).await;
            let _ = sink.send(text(&leased)).await;
        }
        if started && s.cancel {
            let _ = sink.send(text(&ServerFrame::Cancel { lease })).await;
        }
    }
}

async fn serve(cancel: bool) -> Result<(SocketAddr, mpsc::UnboundedReceiver<RunnerFrame>)> {
    let (frames, rx) = mpsc::unbounded_channel();
    let app = Router::new()
        .route("/runner/connect", get(connect))
        .with_state(Server { cancel, frames });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok((addr, rx))
}

fn config(addr: SocketAddr, token: &str) -> Result<JobConfig> {
    Ok(JobConfig {
        connect_url: format!("ws://{addr}/runner/connect").parse()?,
        token: switchyard::secret::Secret::for_tests(token),
        exec: CommandConfig {
            workdir: PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
                .join(format!("sy-job-{}", Uuid::new_v4())),
            grace: Duration::from_millis(300),
            shim: Some(PathBuf::from(env!("CARGO_BIN_EXE_switchyard"))),
            ..CommandConfig::default()
        },
        claude: switchyard::agent::runtime::ClaudeConfig {
            program: PathBuf::from("/nonexistent/claude"),
            server: format!("http://{addr}").parse()?,
            config_dir: None,
            passthrough: Default::default(),
        },
    })
}

#[tokio::test]
async fn a_job_runs_its_one_lease_and_exits_after_finish() -> Result<()> {
    let (addr, mut frames) = serve(false).await?;
    let outcome = tokio::time::timeout(
        Duration::from_secs(20),
        run(config(addr, TOKEN)?, std::future::pending()),
    )
    .await?;
    assert!(outcome.is_ok(), "{outcome:?}");
    // The server reads the last frames after the runner already returned.
    let mut seen = Vec::new();
    while let Ok(Some(f)) = tokio::time::timeout(Duration::from_secs(5), frames.recv()).await {
        let done = matches!(f, RunnerFrame::Finish { .. });
        seen.push(f);
        if done {
            break;
        }
    }
    assert!(
        matches!(&seen[0], RunnerFrame::Hello { capacity: 1, protocol, leases, .. }
            if *protocol == PROTOCOL && leases.is_empty()),
        "{seen:?}"
    );
    let finish = seen.iter().find_map(|f| match f {
        RunnerFrame::Finish { result, .. } => Some(result.clone()),
        _ => None,
    });
    match finish {
        Some(JobResult::Exited {
            exit_code, stdout, ..
        }) => {
            assert_eq!(exit_code, Some(0));
            assert!(stdout.text.contains("out:***"), "{stdout:?}");
            assert!(!stdout.text.contains("hush-123456"));
        }
        other => panic!("expected an exited finish, got {other:?}"),
    }
    Ok(())
}

#[tokio::test]
async fn a_cancel_ends_the_job_with_an_error() -> Result<()> {
    let (addr, _frames) = serve(true).await?;
    let outcome = tokio::time::timeout(
        Duration::from_secs(20),
        run(config(addr, TOKEN)?, std::future::pending()),
    )
    .await?;
    let err = outcome.expect_err("a cancelled job fails");
    assert!(format!("{err:#}").contains("cancelled"), "{err:#}");
    Ok(())
}

#[tokio::test]
async fn a_refused_token_is_final() -> Result<()> {
    let (addr, _frames) = serve(false).await?;
    let started = Instant::now();
    let outcome = run(config(addr, "sy_job_bad")?, std::future::pending()).await;
    assert!(outcome.is_err());
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "no retrying a 401"
    );
    Ok(())
}

#[tokio::test]
async fn a_daemon_refuses_a_lease_with_an_image() -> Result<()> {
    let (addr, mut frames) = serve(false).await?;
    let job = config(addr, TOKEN)?;
    let cfg = switchyard::runner::daemon::DaemonConfig {
        connect_url: job.connect_url.clone(),
        token_file: crate::command_support::runner::token_file(TOKEN)?,
        exec: job.exec.clone(),
        claude: job.claude.clone(),
        home: None,
    };
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let daemon = tokio::spawn(switchyard::runner::daemon::run(cfg, async move {
        let _ = stopped.await;
    }));
    let finish = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(f) = frames.recv().await {
            if let RunnerFrame::Finish { result, .. } = f {
                return Some(result);
            }
        }
        None
    })
    .await?;
    let _ = stop.send(());
    let _ = daemon.await;
    assert_eq!(
        finish,
        Some(JobResult::SpawnFailed {
            message: "image jobs run on the k8s pool only".into()
        })
    );
    Ok(())
}
