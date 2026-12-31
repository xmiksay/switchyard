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
