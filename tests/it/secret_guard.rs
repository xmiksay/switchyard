//! I4: a pack and the MCP control plane never carry a credential, so their types never hold a
//! `secret::Secret` — which is `Deserialize` (#61), so a field of that type would quietly accept
//! one from a pack file or a control-plane call (#72). A source scan of both modules, of the
//! `server::api` / `agent` modules whose types the control plane parses its arguments into
//! (`parse_args::<…>`) and of the `model` files whose types those embed. `server::api::vars` is
//! not among them on purpose: its `PUT` body takes a value from a session only, and the control
//! plane's `var.list` returns names, never a value. `model::authorization` is not either: its
//! `Secret`s are the stored credentials, and no pack or control-plane type embeds it.

/// The `Secret` type named anywhere in code: any use of the identifier outside comments and
/// string literals (`&'a Secret`, `[Secret; N]`, `Box<Secret>`, a multi-line `use`).
const USED: &str = r"\bSecret\b";

/// `src` with every comment, string and char literal blanked (newlines kept, so line numbers
/// hold): a doc comment or a description that says "Secret" is no use of the type.
fn code_only(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let blank = |out: &mut String, s: &[u8]| {
        out.extend(s.iter().map(|&c| if c == b'\n' { '\n' } else { ' ' }));
    };
    let mut i = 0;
    while i < b.len() {
        let rest = &b[i..];
        let end = if rest.starts_with(b"//") {
            i + rest.iter().position(|&c| c == b'\n').unwrap_or(rest.len())
        } else if rest.starts_with(b"/*") {
            i + find(rest, b"*/").map_or(rest.len(), |p| p + 2)
        } else if rest[0] == b'r'
            && (i == 0 || !is_ident(b[i - 1]))
            && let Some(hashes) = rest[1..].iter().position(|&c| c != b'#')
            && rest[1 + hashes] == b'"'
        {
            let close = [b"\"".as_slice(), &vec![b'#'; hashes]].concat();
            let body = 2 + hashes;
            i + body + find(&rest[body..], &close).map_or(rest.len() - body, |p| p + close.len())
        } else if rest[0] == b'"' {
            let mut j = 1;
            while j < rest.len() && rest[j] != b'"' {
                j += if rest[j] == b'\\' { 2 } else { 1 };
            }
            i + (j + 1).min(rest.len())
        } else if rest[0] == b'\'' && rest.get(1) == Some(&b'\\') {
            i + rest[2..]
                .iter()
                .position(|&c| c == b'\'')
                .map_or(rest.len(), |p| p + 3)
        } else if rest[0] == b'\'' && rest.get(2) == Some(&b'\'') {
            i + 3
        } else {
            out.push(char::from(rest[0]));
            i += 1;
            continue;
        };
        blank(&mut out, &b[i..end]);
        i = end;
    }
    out
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

#[test]
fn no_pack_or_control_plane_type_holds_a_secret() -> anyhow::Result<()> {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let used = regex::Regex::new(USED)?;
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
    // The model types a pack or control-plane type embeds.
    for model in [
        "budget",
        "command",
        "endpoint",
        "origin",
        "param",
        "projection",
        "scope",
        "script",
        "setup",
        "slug",
        "string_map",
        "tag",
    ] {
        paths.push(src.join(format!("model/{model}.rs")));
    }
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
        let text = std::fs::read_to_string(&path)?;
        for (n, code) in code_only(&text).lines().enumerate() {
            if used.is_match(code) {
                let line = text.lines().nth(n).unwrap_or_default();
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
    let used = regex::Regex::new(USED)?;
    let hits = |src: &str| used.is_match(&code_only(src));
    for hit in [
        "use crate::secret::Secret;",
        "use crate::secret::{Keyring, Secret};",
        "use crate::secret::{\n    Keyring,\n    Secret,\n};",
        "token: Secret,",
        "Option<Secret>",
        "token: &'a Secret,",
        "keys: [Secret; 2],",
        "m: BTreeMap<String, Box<Secret>>,",
        "let c = '\"'; let s: Secret = x;",
    ] {
        assert!(hits(hit), "{hit}");
    }
    for miss in [
        r#""description": "Secret scope variables""#,
        "\"a multi-line \\\n Secret description\"",
        "// a Secret in a comment",
        "/* Secret */ x: SecretBackend,",
        r##"r#"Secret"#"##,
    ] {
        assert!(!hits(miss), "{miss}");
    }
    Ok(())
}
