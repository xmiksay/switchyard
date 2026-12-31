//! Agent memory end to end (issue #65, the runner side): the real daemon and the fake `claude`
//! (`tests/fixtures/fake_claude/claude`'s memory verbs). A run's memory write is stored and
//! unread, the next run finds it in its workspace and its index quoted in `.claude/CLAUDE.md`,
//! native auto-memory is off; refusals (bad brief, bad name, the generated index, over the limit)
//! land in `.claude/memory/.refused` and the run's stderr; a scope variable's value is masked on
//! the way up and the masked text written back; a write over a version someone else stored
//! meanwhile comes back merged; a session's continuation gets the memory as of its own start.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use axum::http::{Method, StatusCode};
use base64::Engine;
use serde_json::{Value, json};

use switchyard::agent::memory::MemoryLimits;
use switchyard::model::{MemoryAuthor, Scope};
use switchyard::secret::Secret;

use crate::agent_support::{self, session};
use crate::common::versions;
use crate::memory_support::{live, md, put, version};
use crate::nested_support::World;

/// `memwrite:<file>/<base64 text>` for the fake CLI.
fn memwrite(file: &str, text: &str) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(text);
    format!("memwrite:{file}/{b64}")
}

/// The reviewer with time for the fake's waits, `memory` limits and `vars`, approved.
async fn reviewer(w: &World, memory: Option<MemoryLimits>, vars: &[&str]) -> Result<()> {
    let mut spec = agent_support::reviewer();
    spec.max_duration_ms = 30_000;
    spec.memory = memory;
    spec.vars = vars.iter().map(|v| (*v).to_owned()).collect();
    versions::put(
        &w.stores,
        w.admin_id,
        vec![versions::agent("reviewer", &spec)],
    )
    .await
}

/// A succeeded `reviewer` test run with `extra` for the fake; its body.
async fn run(w: &World, extra: &str) -> Result<Value> {
    let (status, body) = agent_support::test_run(
        w,
        &w.admin_cookie,
        "reviewer",
        json!({"vars": {"scenario": "success", "extra": extra}, "prompt": "PR #7"}),
    )
    .await;
    if !status.is_success() || body["status"] != json!("succeeded") {
        bail!("{status} {body:#}");
    }
    Ok(body)
}

fn stderr(body: &Value) -> String {
    body["exec"]["stderr"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

async fn stored(w: &World, file: &str) -> Result<switchyard::model::MemoryFile> {
    w.stores
        .memory()
        .get(&live("reviewer"), file)
        .await?
        .with_context(|| format!("{file} not stored"))
}

#[tokio::test]
async fn a_runs_memory_is_stored_and_the_next_run_starts_with_it() -> Result<()> {
    let w = agent_support::world().await?;
    reviewer(&w, None, &[]).await?;
    let extra = [
        memwrite("notes", &md("Deploy order", "migrations first")),
        memwrite("nohead", "no heading"),
        memwrite("Bad", &md("b", "")),
        "memwrite-index".into(),
        "memwait:1500".into(),
        "memrefused".into(),
    ]
    .join(" ");
    let body = run(&w, &extra).await?;
    let run_id = body["run_id"].as_str().context("run_id")?.to_owned();
    let notes = stored(&w, "notes").await?;
    assert_eq!(
        notes.content.as_deref(),
        Some("# Deploy order\nmigrations first")
    );
    assert_eq!(notes.updated_by_run, Some(run_id.parse()?));
    assert!(
        w.stores
            .memory()
            .get(&live("reviewer"), "nohead")
            .await?
            .is_none()
    );
    let err = stderr(&body);
    let refused = err
        .lines()
        .find_map(|l| l.strip_prefix("memrefused: "))
        .with_context(|| format!("no .refused in {err}"))?;
    for needle in [
        "nohead.md: bad_h1 (",
        "Bad.md: bad_slug (",
        "MEMORY.md: generated_index (",
    ] {
        assert!(refused.contains(needle), "{needle:?} not in {refused}");
    }
    let events = agent_support::stream_lines(&w, &run_id, "stderr").await?;
    assert!(
        events.contains(&"memory: refused nohead.md: bad_h1".to_owned()),
        "{events:?}"
    );
    // Unread until someone with `write` acknowledges it.
    let (status, view) = w
        .json(
            Method::GET,
            "/api/agents/reviewer/memory",
            None,
            Some(&w.admin_cookie),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{view:?}");
    assert_eq!(view["unread"], json!(1), "{view:#}");

    // The next run: the file, the index (not the edited one) and the block in CLAUDE.md.
    let body = run(&w, "memshow:notes").await?;
    let err = stderr(&body);
    for needle in [
        "memshow notes: # Deploy order|migrations first",
        "memory-files: MEMORY.md notes.md \n",
        "notes.md — Deploy order",
        "claude-md: <!-- switchyard:memory -->|## Memory|",
        "auto-memory-env: 1\n",
        r#"--settings {"autoMemoryEnabled":false} --setting-sources project"#,
    ] {
        assert!(err.contains(needle), "{needle:?} not in {err}");
    }
    let ctx = err
        .lines()
        .find_map(|l| l.strip_prefix("claude-md: "))
        .unwrap_or_default();
    assert!(ctx.contains("````markdown|# Agent memory|"), "{ctx}");
    assert!(!ctx.contains("@memory/"), "{ctx}");
    w.db.teardown().await
}

#[tokio::test]
async fn limits_masking_and_a_concurrent_write() -> Result<()> {
    let w = agent_support::world().await?;
    const SECRET: &str = "memory-secret-value-xyz";
    w.stores
        .var()
        .set(
            Scope::Space,
            "MEM_SECRET",
            &Secret::for_tests(SECRET),
            Some(w.admin_id),
        )
        .await?;
    let limits = MemoryLimits {
        max_files: 2,
        max_bytes: 4096,
    };
    reviewer(&w, Some(limits), &["MEM_SECRET"]).await?;
    let view = live("reviewer");
    let v1 = version(
        &put(
            &w.stores,
            &view,
            "notes",
            None,
            &md("Notes", "base"),
            MemoryAuthor::User(w.admin_id),
        )
        .await?,
    );
    // The run signals its start with a memory of its own; then a person stores `notes` over the
    // version the run started with, before the run writes it too.
    let extra = [
        memwrite("signal", &md("Started", "")),
        "memwait:2500".into(),
        memwrite("notes", &md("Notes", &format!("mine {SECRET}"))),
        memwrite("third", &md("Third", "")),
        "memwait:2000".into(),
        "memshow:notes".into(),
        "memrefused".into(),
    ]
    .join(" ");
    let person = async {
        let until = Instant::now() + Duration::from_secs(30);
        while w.stores.memory().get(&view, "signal").await?.is_none() {
            if Instant::now() > until {
                bail!("the run never started writing");
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        put(
            &w.stores,
            &view,
            "notes",
            Some(v1),
            &md("Notes", "theirs"),
            MemoryAuthor::User(w.admin_id),
        )
        .await
    };
    let (body, theirs) = tokio::join!(run(&w, &extra), person);
    let body = body?;
    theirs?;
    let notes = stored(&w, "notes").await?;
    assert!(notes.conflict, "{notes:?}");
    let content = notes.content.unwrap_or_default();
    assert!(
        content.contains("theirs") && content.contains("mine ***") && !content.contains(SECRET),
        "{content}"
    );
    let err = stderr(&body);
    assert!(!err.contains(SECRET), "{err}");
    // The merged, masked text came back into the workspace.
    let shown = err
        .lines()
        .find_map(|l| l.strip_prefix("memshow notes: "))
        .unwrap_or_default();
    assert!(
        shown.contains("<<<<<<< stored|theirs|=======|mine ***|"),
        "{shown}"
    );
    // Two files already (signal, notes): the third is over the limit.
    assert!(
        err.contains("third.md: too_many_files ("),
        "no refusal in {err}"
    );
    assert!(w.stores.memory().get(&view, "third").await?.is_none());
    w.db.teardown().await
}

#[tokio::test]
async fn a_continued_session_starts_with_the_memory_as_of_its_start() -> Result<()> {
    let w = agent_support::world().await?;
    let view = live("chatty");
    let v1 = version(
        &put(
            &w.stores,
            &view,
            "notes",
            None,
            &md("First", "one"),
            MemoryAuthor::User(w.admin_id),
        )
        .await?,
    );
    let id = session::start(&w, &w.admin_cookie, "turn", "memshow:notes").await?;
    session::wait(&w, &id, session::turns(1)).await?;
    session::stop(&w, &w.admin_cookie, &id).await;
    let ended = session::wait(&w, &id, session::ended).await?;
    let first = ended["current_run_id"].as_str().context("run")?.to_owned();
    // A stopped run's body is dropped: its live stderr lines tell.
    let err = agent_support::stream_lines(&w, &first, "stderr")
        .await?
        .join("\n");
    assert!(err.contains("memshow notes: # First|one"), "{err}");
    // Changed through the API while no run holds it.
    let (status, body) = w
        .json(
            Method::PUT,
            "/api/agents/chatty/memory/files/notes",
            None,
            Some(&w.admin_cookie),
            Some(json!({"content": md("Second", "two"), "base_version": v1})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    let (status, sent) =
        session::send(&w, &w.admin_cookie, &id, "memshow:notes scenario:turn").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{sent:?}");
    let next = sent["run_id"].as_str().context("run_id")?.to_owned();
    session::wait(&w, &id, |v| {
        session::ended(v) && v["current_run_id"] == json!(next)
    })
    .await?;
    let err = agent_support::stream_lines(&w, &next, "stderr")
        .await?
        .join("\n");
    assert!(err.contains("memshow notes: # Second|two"), "{err}");
    assert!(err.contains("notes.md — Second"), "{err}");
    w.db.teardown().await
}
