//! I4: a pack and the MCP control plane never carry a credential, so their types never hold a
//! `secret::Secret` — which is `Deserialize` (#61), so a field of that type would quietly accept
//! one from a pack file or a control-plane call (#72). A source scan of both modules and of the
//! `server::api` / `agent` modules whose types the control plane parses its arguments into
//! (`parse_args::<…>`). `server::api::vars` is not among them on purpose: its `PUT` body takes
//! a value from a session only, and the control plane's `var.list` returns names, never a value.

#[test]
fn no_pack_or_control_plane_type_holds_a_secret() -> anyhow::Result<()> {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    // `secret::Secret`, `secret::{.., Secret}`, `: Secret`, `<Secret>`, `(Secret`, `, Secret`.
    let used = regex::Regex::new(r"secret::(\{[^}]*)?\bSecret\b|[:<(,]\s*Secret\b")?;
    let mut found = Vec::new();
    let mut paths = vec![
        src.join("pack"),
        src.join("server/mcp/control"),
        // What the control plane deserializes into outside its own module.
        src.join("server/api/dto.rs"),
        src.join("server/api/tags.rs"),
        src.join("server/api/script_state_args.rs"),
        src.join("agent/spec.rs"),
    ];
    while let Some(path) = paths.pop() {
        if path.is_dir() {
            for entry in std::fs::read_dir(&path)? {
                paths.push(entry?.path());
            }
            continue;
        }
        anyhow::ensure!(path.exists(), "{} is gone: update the scan", path.display());
        if path.extension().is_none_or(|e| e != "rs") {
            continue;
        }
        for (n, line) in std::fs::read_to_string(&path)?.lines().enumerate() {
            let code = line.split("//").next().unwrap_or_default();
            if used.is_match(code) {
                found.push(format!("{}:{}: {}", path.display(), n + 1, line.trim()));
            }
        }
    }
    assert!(
        found.is_empty(),
        "a Secret in a pack or control-plane type:\n{}",
        found.join("\n")
    );
    Ok(())
}

#[test]
fn the_scan_finds_what_it_looks_for() -> anyhow::Result<()> {
    let used = regex::Regex::new(r"secret::(\{[^}]*)?\bSecret\b|[:<(,]\s*Secret\b")?;
    for hit in [
        "use crate::secret::Secret;",
        "use crate::secret::{Keyring, Secret};",
        "token: Secret,",
        "Option<Secret>",
    ] {
        assert!(used.is_match(hit), "{hit}");
    }
    assert!(!used.is_match(r#""description": "Secret scope variables""#));
    Ok(())
}
