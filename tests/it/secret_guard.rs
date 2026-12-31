//! I4: a pack and the MCP control plane never carry a credential, so their types never hold a
//! `secret::Secret` — which is `Deserialize` (#61), so a field of that type would quietly accept
//! one from a pack file or a control-plane call (#72). A source scan of both modules.

#[test]
fn no_pack_or_control_plane_type_holds_a_secret() -> anyhow::Result<()> {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    // `secret::Secret`, `secret::{.., Secret}`, `: Secret`, `<Secret>`, `(Secret`, `, Secret`.
    let used = regex::Regex::new(r"secret::(\{[^}]*)?\bSecret\b|[:<(,]\s*Secret\b")?;
    let mut found = Vec::new();
    let mut dirs = vec![src.join("pack"), src.join("server/mcp/control")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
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
