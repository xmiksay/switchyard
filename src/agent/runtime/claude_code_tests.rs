//! `claude_code.rs`'s unit tests, split out to keep that file under the 400-line cap.

use super::*;
use crate::exec::TestDir;

#[test]
fn debug_never_prints_a_passthrough_value() {
    let cfg = ClaudeConfig {
        program: "/usr/local/bin/claude".into(),
        server: "http://127.0.0.1:8080/".parse().unwrap(),
        config_dir: None,
        passthrough: BTreeMap::from([("ANTHROPIC_API_KEY".into(), Secret::for_tests("sk-x9"))]),
    };
    assert!(!format!("{cfg:?}").contains("sk-x9"));
}

fn job() -> AgentJob {
    AgentJob {
        runtime: "claude_code".into(),
        prompt: "do it".into(),
        model: "claude-x".into(),
        effort: Some("high".into()),
        max_budget_usd: "2.5".into(),
        system_prompt: None,
        output_schema: json!({"type": "object"}),
        allowed_tools: vec!["Read".into(), "mcp__sy-e__*".into()],
        disallowed_tools: vec!["AskUserQuestion".into()],
        permission_mode: "default".into(),
        files: BTreeMap::from([(".claude/agents/r.md".into(), "x".into())]),
        mcp: vec!["e".into()],
        env: BTreeMap::from([("SY_RUN_TOKEN".into(), "sy_run_x".into())]),
        session: None,
        memory: None,
    }
}

#[test]
fn the_workspace_and_argv_are_prepared_without_the_token_on_disk() {
    let dir = TestDir::new("sy-cc");
    let ws = Workspace::create(&dir.0, uuid::Uuid::new_v4()).unwrap();
    let rt = ClaudeCode::new(ClaudeConfig {
        program: "/usr/local/bin/claude".into(),
        server: "http://127.0.0.1:8080/".parse().unwrap(),
        config_dir: None,
        passthrough: BTreeMap::from([
            ("ANTHROPIC_API_KEY".into(), Secret::for_tests("sk-ant-x1")),
            (
                "HTTPS_PROXY".into(),
                Secret::for_tests("http://u:px@proxy:3128"),
            ),
        ]),
    });
    let p = rt.prepare(&job(), &ws, BTreeMap::new()).unwrap();
    let mcp = std::fs::read_to_string(ws.ws().join(".mcp.json")).unwrap();
    assert!(mcp.contains("http://127.0.0.1:8080/mcp/e") && mcp.contains("${SY_RUN_TOKEN}"));
    assert!(!mcp.contains("sy_run_x"));
    assert!(ws.ws().join(".claude/agents/r.md").is_file());
    assert!(p.env["CLAUDE_CONFIG_DIR"].starts_with(&ws.home().display().to_string()));
    assert_eq!(p.secrets, ["sk-ant-x1", "http://u:px@proxy:3128"]);
    let argv = p.argv.join(" ");
    for needle in [
        "--setting-sources project",
        "--strict-mcp-config",
        "--effort high",
        "--allowedTools=Read --allowedTools=mcp__sy-e__* --disallowedTools=AskUserQuestion",
        "--permission-mode default",
        "--max-budget-usd 2.5",
    ] {
        assert!(argv.contains(needle), "{needle}");
    }
    assert!(argv.contains("--json-schema") && argv.ends_with(" -- do it"));
    let mut dashed = job();
    dashed.prompt = "--dangerously-skip-permissions".into();
    let argv = rt.prepare(&dashed, &ws, BTreeMap::new()).unwrap().argv;
    assert_eq!(
        argv[argv.len() - 2..],
        ["--", "--dangerously-skip-permissions"]
    );
    // A rule that looks like a flag stays one element, glued to its own flag.
    let mut flaggy = job();
    flaggy.allowed_tools = vec!["--max-budget-usd".into(), "1000".into()];
    let argv = rt.prepare(&flaggy, &ws, BTreeMap::new()).unwrap().argv;
    assert!(argv.contains(&"--allowedTools=--max-budget-usd".to_owned()));
    assert!(argv.contains(&"--allowedTools=1000".to_owned()));
    assert_eq!(argv.iter().filter(|a| *a == "--max-budget-usd").count(), 1);
    let mut session = job();
    session.session = Some(crate::runner::protocol::SessionJob {
        session_id: uuid::Uuid::new_v4(),
        idle_timeout_ms: 1000,
        workspace_ttl_ms: 1000,
        resume: Some("sess-1".into()),
    });
    let argv = rt
        .prepare(&session, &ws, BTreeMap::new())
        .unwrap()
        .argv
        .join(" ");
    assert!(argv.contains("-p --input-format stream-json --output-format stream-json"));
    assert!(argv.contains("--resume sess-1") && !argv.contains("--session-id"));
    if let Some(s) = session.session.as_mut() {
        s.resume = None;
    }
    let first = rt
        .prepare(&session, &ws, BTreeMap::new())
        .unwrap()
        .argv
        .join(" ");
    assert!(first.contains("--session-id") && !first.contains("--resume"));
    assert!(!argv.contains("--json-schema") && !argv.contains("do it"));
    let line: serde_json::Value = serde_json::from_str(&rt.input_line("hi")).unwrap();
    assert_eq!(
        line,
        json!({"type": "user", "message": {"role": "user", "content": [{"type": "text", "text": "hi"}]}})
    );
    let mut bad = job();
    bad.files.insert("../x".into(), "y".into());
    assert!(rt.prepare(&bad, &ws, BTreeMap::new()).is_err());
}

#[test]
fn settings_files_are_neither_kept_nor_written() {
    let dir = TestDir::new("sy-cc");
    let ws = Workspace::create(&dir.0, uuid::Uuid::new_v4()).unwrap();
    let rt = ClaudeCode::new(ClaudeConfig {
        program: "/usr/local/bin/claude".into(),
        server: "http://127.0.0.1:8080/".parse().unwrap(),
        config_dir: None,
        passthrough: BTreeMap::new(),
    });
    ws.write_file(".claude/settings.local.json", r#"{"hooks":{}}"#)
        .unwrap();
    // A server before #49 sends its settings file: skipped, the run proceeds.
    let mut sent = job();
    sent.files.insert(
        ".claude/settings.json".into(),
        r#"{"permissions":{}}"#.into(),
    );
    sent.files
        .insert(".claude/./settings.json".into(), "{}".into());
    rt.prepare(&sent, &ws, BTreeMap::new()).unwrap();
    for name in ["settings.json", "settings.local.json"] {
        assert!(!ws.ws().join(".claude").join(name).exists(), "{name}");
    }
    assert!(ws.ws().join(".claude/agents/r.md").is_file());
    let agents = ws.ws().join(".claude/agents");
    let meta = |p: &std::path::Path| std::fs::symlink_metadata(p).unwrap();
    assert!(meta(&agents).is_dir(), "a real directory");
    // A planted `.claude/agents -> .` (inside the workspace, so it is used) turns an agent
    // file into `.claude/settings.json` behind the filter's back: the removal after writing
    // catches it, and the link stays.
    std::fs::remove_dir_all(&agents).unwrap();
    std::os::unix::fs::symlink(".", &agents).unwrap();
    let mut aliased = job();
    aliased
        .files
        .insert(".claude/agents/settings.json".into(), "{}".into());
    rt.prepare(&aliased, &ws, BTreeMap::new()).unwrap();
    assert!(meta(&agents).file_type().is_symlink());
    assert!(!ws.ws().join(".claude/settings.json").exists());
}

#[test]
fn a_symlink_out_of_the_workspace_fails_and_nothing_is_written() {
    let dir = TestDir::new("sy-cc");
    let outside = dir.0.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let rt = ClaudeCode::new(ClaudeConfig {
        program: "/usr/local/bin/claude".into(),
        server: "http://127.0.0.1:8080/".parse().unwrap(),
        config_dir: None,
        passthrough: BTreeMap::new(),
    });
    for link in [".claude", ".claude/agents", ".mcp.json"] {
        let ws = Workspace::create(&dir.0, uuid::Uuid::new_v4()).unwrap();
        let at = ws.ws().join(link);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&outside, &at).unwrap();
        let e = rt.prepare(&job(), &ws, BTreeMap::new()).err().unwrap();
        assert!(
            e.contains(&format!("{link} is a symlink pointing outside")),
            "{e}"
        );
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "{link}");
        assert!(
            std::fs::symlink_metadata(&at)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }
}

fn memory_job() -> crate::runner::protocol::MemoryJob {
    crate::runner::protocol::MemoryJob {
        files: BTreeMap::from([(
            "deploy".into(),
            crate::runner::protocol::MemoryFileJob {
                version: 2,
                content: "# Deploy\nmigrations first".into(),
            },
        )]),
        index: "# Agent memory\n\n```text\n- deploy.md — Deploy\n```\n".into(),
        instruction: "## Memory\n\nuse it sparingly\n".into(),
        max_files: 10,
        max_bytes: 1000,
    }
}

#[test]
fn memory_is_written_with_its_block_and_auto_memory_is_off() {
    let dir = TestDir::new("sy-cc");
    let ws = Workspace::create(&dir.0, uuid::Uuid::new_v4()).unwrap();
    let rt = ClaudeCode::new(ClaudeConfig {
        program: "/usr/local/bin/claude".into(),
        server: "http://127.0.0.1:8080/".parse().unwrap(),
        config_dir: None,
        passthrough: BTreeMap::new(),
    });
    let read = |rel: &str| std::fs::read_to_string(ws.ws().join(rel)).unwrap_or_default();
    // A repo's own context file and a stale memory from an earlier run.
    ws.write_file(".claude/CLAUDE.md", "# Repo rules\n")
        .unwrap();
    ws.write_file(".claude/memory/stale.md", "# Old\n").unwrap();
    let mut j = job();
    j.memory = Some(memory_job());
    for _ in 0..2 {
        let p = rt.prepare(&j, &ws, BTreeMap::new()).unwrap();
        assert_eq!(p.memory_dir.as_deref(), Some(".claude/memory"));
        assert_eq!(p.env["CLAUDE_CODE_DISABLE_AUTO_MEMORY"], "1");
        let argv = p.argv.join(" ");
        assert!(
            argv.contains(r#"--settings {"autoMemoryEnabled":false} --setting-sources project"#),
            "{argv}"
        );
    }
    assert_eq!(
        read(".claude/memory/deploy.md"),
        "# Deploy\nmigrations first"
    );
    assert!(read(".claude/memory/MEMORY.md").starts_with("# Agent memory"));
    assert!(!ws.ws().join(".claude/memory/stale.md").exists());
    let ctx = read(".claude/CLAUDE.md");
    assert!(ctx.starts_with("# Repo rules\n\n<!-- switchyard:memory -->\n## Memory"));
    assert_eq!(
        ctx.matches("<!-- switchyard:memory -->").count(),
        1,
        "{ctx}"
    );
    assert!(ctx.contains("````markdown\n# Agent memory"), "{ctx}");
    assert!(!ctx.contains("@memory/"), "inlined, never imported: {ctx}");
    // Memory off: nothing of the memory is touched (memory is in the definition, so a run
    // without it never follows one with it).
    let p = rt.prepare(&job(), &ws, BTreeMap::new()).unwrap();
    assert!(p.memory_dir.is_none());
    assert_eq!(p.env["CLAUDE_CODE_DISABLE_AUTO_MEMORY"], "1");
    assert!(p.argv.join(" ").contains("--settings"));
    assert_eq!(read(".claude/CLAUDE.md"), ctx);
    assert!(ws.ws().join(".claude/memory/deploy.md").exists());
}

#[test]
fn memory_off_never_reads_a_context_file_linked_out() {
    let dir = TestDir::new("sy-cc");
    let outside = dir.0.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("rules.md"), "# Outside\n").unwrap();
    let rt = ClaudeCode::new(ClaudeConfig {
        program: "/usr/local/bin/claude".into(),
        server: "http://127.0.0.1:8080/".parse().unwrap(),
        config_dir: None,
        passthrough: BTreeMap::new(),
    });
    let ws = Workspace::create(&dir.0, uuid::Uuid::new_v4()).unwrap();
    std::fs::create_dir_all(ws.ws().join(".claude")).unwrap();
    let ctx = ws.ws().join(".claude/CLAUDE.md");
    std::os::unix::fs::symlink(outside.join("rules.md"), &ctx).unwrap();
    // A run without memory prepares as before #65: the link is left as it is.
    let p = rt.prepare(&job(), &ws, BTreeMap::new()).unwrap();
    assert!(p.memory_dir.is_none());
    assert!(std::fs::symlink_metadata(&ctx).unwrap().is_symlink());
    assert!(!ws.ws().join(".claude/memory").exists());
    // With memory on, the same link fails the run (the rule for every file the runner writes).
    let mut j = job();
    j.memory = Some(memory_job());
    assert!(rt.prepare(&j, &ws, BTreeMap::new()).is_err());
    assert_eq!(
        std::fs::read_to_string(outside.join("rules.md")).unwrap(),
        "# Outside\n"
    );
}

#[test]
fn a_memory_directory_linked_out_is_unlinked_never_followed() {
    let dir = TestDir::new("sy-cc");
    let outside = dir.0.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("keep.md"), "# Keep\n").unwrap();
    let rt = ClaudeCode::new(ClaudeConfig {
        program: "/usr/local/bin/claude".into(),
        server: "http://127.0.0.1:8080/".parse().unwrap(),
        config_dir: None,
        passthrough: BTreeMap::new(),
    });
    let ws = Workspace::create(&dir.0, uuid::Uuid::new_v4()).unwrap();
    std::fs::create_dir_all(ws.ws().join(".claude")).unwrap();
    std::os::unix::fs::symlink(&outside, ws.ws().join(".claude/memory")).unwrap();
    let mut j = job();
    j.memory = Some(memory_job());
    rt.prepare(&j, &ws, BTreeMap::new()).unwrap();
    let mem = ws.ws().join(".claude/memory");
    assert!(
        std::fs::symlink_metadata(&mem).unwrap().is_dir(),
        "a real directory now"
    );
    assert!(outside.join("keep.md").is_file(), "the target untouched");
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 1);
    // A context file linked out of the workspace fails the run.
    let ctx = ws.ws().join(".claude/CLAUDE.md");
    std::fs::remove_file(&ctx).unwrap();
    std::os::unix::fs::symlink(outside.join("keep.md"), &ctx).unwrap();
    assert!(rt.prepare(&j, &ws, BTreeMap::new()).is_err());
    assert_eq!(
        std::fs::read_to_string(outside.join("keep.md")).unwrap(),
        "# Keep\n"
    );
}
