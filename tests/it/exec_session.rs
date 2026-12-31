//! A session agent on the local executor (roadmap Fáze 8), against the fake `claude`: the first
//! message comes from the job's prompt, later ones from `SessionIo::input`, every turn is reported,
//! the idle timeout closes stdin and the CLI ends on its own; the workspace outlives the run and a
//! continuation (`--resume`, no setup) finds it — a missing one is `session_workspace_gone`.

use crate::exec_support;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use tokio::sync::mpsc;
use uuid::Uuid;

use switchyard::agent::runtime::{ClaudeCode, ClaudeConfig};
use switchyard::exec::{ExecOutcome, Job, LocalExecutor, SessionIo};
use switchyard::runner::protocol::{AgentJob, JobMain, SessionJob, SetupStep, TurnReport};

fn executor() -> (Arc<LocalExecutor>, PathBuf) {
    let (exec, dir) = exec_support::executor(2);
    let exec = Arc::try_unwrap(exec).unwrap_or_else(|_| unreachable!("fresh executor"));
    let claude = ClaudeCode::new(ClaudeConfig {
        program: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/fake_claude/claude"),
        server: "http://127.0.0.1:9/".parse().expect("url"),
        config_dir: None,
        passthrough: BTreeMap::new(),
    });
    (Arc::new(exec.with_agents(Arc::new(claude))), dir)
}

fn session_job(session_id: Uuid, resume: Option<&str>, prompt: &str) -> Job {
    let mut job = exec_support::job("unused");
    job.main = JobMain::Agent(AgentJob {
        runtime: "claude_code".into(),
        prompt: prompt.into(),
        model: "claude-fake".into(),
        effort: None,
        max_budget_usd: "1".into(),
        system_prompt: None,
        output_schema: serde_json::Value::Null,
        allowed_tools: Vec::new(),
        disallowed_tools: Vec::new(),
        permission_mode: "default".into(),
        files: BTreeMap::new(),
        mcp: Vec::new(),
        env: BTreeMap::new(),
        session: Some(SessionJob {
            session_id,
            idle_timeout_ms: 700,
            workspace_ttl_ms: 60_000,
            resume: resume.map(str::to_owned),
        }),
        memory: None,
    });
    job.setup = vec![SetupStep::Run {
        cwd: String::new(),
        argv: vec![
            "/bin/sh".into(),
            "-c".into(),
            "echo set-up >> setup.log".into(),
        ],
        env: BTreeMap::new(),
        max_duration_ms: 5000,
    }];
    job
}

struct Io {
    input: mpsc::Sender<String>,
    turns: mpsc::Receiver<TurnReport>,
}

fn open_io(job: &mut Job) -> Io {
    let (input, input_rx) = mpsc::channel(4);
    let (turns_tx, turns) = mpsc::channel(4);
    job.session = Some(SessionIo {
        input: input_rx,
        turns: turns_tx,
    });
    Io { input, turns }
}

fn ws(dir: &std::path::Path, id: Uuid) -> PathBuf {
    dir.join("sessions").join(id.to_string()).join("ws")
}

#[tokio::test]
async fn turns_messages_idle_and_resume() -> Result<()> {
    let (exec, dir) = executor();
    let id = Uuid::new_v4();
    let mut job = session_job(id, None, "first scenario:turn");
    let mut io = open_io(&mut job);
    let run = tokio::spawn({
        let exec = Arc::clone(&exec);
        async move { exec_support::run(&exec, job).await }
    });
    let first = tokio::time::timeout(Duration::from_secs(10), io.turns.recv()).await?;
    assert_eq!(first.as_ref().map(|t| t.turn), Some(1), "{first:?}");
    io.input.send("second".into()).await?;
    let second = tokio::time::timeout(Duration::from_secs(10), io.turns.recv()).await?;
    let second = second.unwrap_or_default();
    assert_eq!(second.turn, 2);
    assert!(
        (second.cost_usd.unwrap_or(0.0) - 0.01).abs() < 1e-9,
        "{second:?}"
    );
    assert_eq!(second.session_id.as_deref(), Some("sess-1"));
    // No third message: the idle timeout closes stdin and the CLI ends by itself.
    let outcome = tokio::time::timeout(Duration::from_secs(10), run).await??;
    let ExecOutcome::Finished(f) = outcome else {
        panic!("{outcome:?}")
    };
    assert_eq!(f.exit_code, Some(0));
    let report = f.agent.unwrap_or_default();
    assert!(report.idle_closed, "{report:?}");
    let stderr = exec_support::text(&f.stderr);
    assert!(
        stderr.contains("message 1: first scenario:turn"),
        "{stderr}"
    );
    assert!(stderr.contains("message 2: second"), "{stderr}");
    assert!(
        ws(&dir, id).join("setup.log").is_file(),
        "the workspace stays"
    );

    // A continuation: same workspace, `--resume`, no setup.
    let mut job = session_job(id, Some("sess-1"), "again");
    let mut io2 = open_io(&mut job);
    let run = tokio::spawn({
        let exec = Arc::clone(&exec);
        async move { exec_support::run(&exec, job).await }
    });
    let t = tokio::time::timeout(Duration::from_secs(10), io2.turns.recv()).await?;
    assert_eq!(t.map(|t| t.turn), Some(1));
    let ExecOutcome::Finished(f) = tokio::time::timeout(Duration::from_secs(10), run).await??
    else {
        panic!("not finished")
    };
    let stderr = exec_support::text(&f.stderr);
    assert!(stderr.contains("resumed:sess-1"), "{stderr}");
    let setups = std::fs::read_to_string(ws(&dir, id).join("setup.log"))?;
    assert_eq!(setups.lines().count(), 1, "setup ran once");
    drop(io2.input);

    // A session whose workspace is gone cannot continue.
    let job = session_job(Uuid::new_v4(), Some("sess-1"), "x");
    match exec_support::run(&exec, job).await {
        ExecOutcome::SpawnFailed(m) => {
            assert!(m.starts_with(switchyard::exec::SESSION_GONE), "{m}")
        }
        other => panic!("{other:?}"),
    }
    drop(io.input);
    let _ = std::fs::remove_dir_all(dir);
    Ok(())
}

#[tokio::test]
async fn a_crash_mid_turn_ends_the_process_with_what_it_said() -> Result<()> {
    let (exec, dir) = executor();
    let mut job = session_job(Uuid::new_v4(), None, "scenario:crash_mid_turn");
    let (lines_tx, mut lines) = mpsc::channel(256);
    job.lines = Some(lines_tx);
    let _io = open_io(&mut job);
    let ExecOutcome::Finished(f) = exec_support::run(&exec, job).await else {
        panic!("not finished")
    };
    assert_eq!(f.exit_code, Some(1));
    let report = f.agent.unwrap_or_default();
    assert_eq!(report.subtype, None, "no result");
    assert!(!report.idle_closed);
    let mut chat = Vec::new();
    while let Ok(l) = lines.try_recv() {
        if l.stream == switchyard::exec::Stream::Chat {
            chat.push(l.line);
        }
    }
    assert!(chat.iter().any(|l| l.contains("\"tool_use\"")), "{chat:?}");
    let _ = std::fs::remove_dir_all(dir);
    Ok(())
}
