//! `GET /skill/switchyard.zip` (issue #48): the Claude Code / Agent skill that teaches a client
//! agent how this server works, versioned with it. Public — it holds only what the public docs
//! hold, never a secret, a token or a host.
//!
//! **One source.** The hand-written part is `skills/switchyard/` (`SKILL.md` + `reference/*.md`),
//! embedded by `rust-embed` like `plugins/`. The Rune reference is not restated there: the
//! repository's `docs/scripting*.md` are embedded with `include_str!` and shipped as
//! `reference/scripting*.md`, so the skill cannot drift from them. A link of theirs to a doc the
//! zip does not carry is reduced to its text ([`unlink`]). `{{version}}` in any file becomes the
//! server's `CARGO_PKG_VERSION`.
//!
//! The archive (root directory `switchyard/`, so `rm -rf ~/.claude/skills/switchyard && unzip -d
//! ~/.claude/skills/ switchyard.zip` installs or replaces it) is
//! built once per process and is the same bytes every time ([`zip`]).

pub mod zip;

use std::collections::BTreeMap;
use std::sync::LazyLock;

use anyhow::{Context, Result};
use axum::body::Bytes;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "skills/switchyard"]
struct SkillFiles;

/// The zip's root directory.
pub const ROOT: &str = "switchyard";

const VERSION_PLACEHOLDER: &str = "{{version}}";

/// The scripting reference, shipped verbatim (bar [`unlink`]) under `reference/`.
const DOCS: &[(&str, &str)] = &[
    ("scripting.md", include_str!("../../../docs/scripting.md")),
    (
        "scripting_agents.md",
        include_str!("../../../docs/scripting_agents.md"),
    ),
    (
        "scripting_commands.md",
        include_str!("../../../docs/scripting_commands.md"),
    ),
    (
        "scripting_endpoint.md",
        include_str!("../../../docs/scripting_endpoint.md"),
    ),
    (
        "scripting_triggers.md",
        include_str!("../../../docs/scripting_triggers.md"),
    ),
];

/// Every file of the skill: its path inside the zip → its text, version filled in. Only
/// `*.md` is taken, so a stray file in the folder (`.DS_Store`, an editor's swap file) is neither
/// shipped nor able to fail the bundle as not UTF-8. (`rust-embed`'s `#[include]` would need its
/// `include-exclude` feature and the `globset` crate.)
pub fn files() -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for name in SkillFiles::iter().filter(|n| n.ends_with(".md")) {
        let file = SkillFiles::get(&name).with_context(|| format!("skill file {name}"))?;
        let text = std::str::from_utf8(&file.data)
            .with_context(|| format!("skill file {name} is not UTF-8"))?;
        out.insert(format!("{ROOT}/{name}"), text.to_owned());
    }
    let shipped: Vec<&str> = DOCS.iter().map(|(name, _)| *name).collect();
    for (name, text) in DOCS {
        out.insert(format!("{ROOT}/reference/{name}"), unlink(text, &shipped));
    }
    let version = env!("CARGO_PKG_VERSION");
    Ok(out
        .into_iter()
        .map(|(path, text)| (path, text.replace(VERSION_PLACEHOLDER, version)))
        .collect())
}

/// `text` with every relative Markdown link to a file not in `shipped` replaced by its label —
/// the docs link the repository's design records, which the zip does not carry. Web links,
/// anchors and links between shipped files stay.
fn unlink(text: &str, shipped: &[&str]) -> String {
    static LINK: LazyLock<Option<regex::Regex>> =
        LazyLock::new(|| regex::Regex::new(r"\[([^\]]+)\]\(([^)\s]+)\)").ok());
    let Some(link) = LINK.as_ref() else {
        return text.to_owned();
    };
    link.replace_all(text, |c: &regex::Captures<'_>| {
        let target = &c[2];
        let file = target.split('#').next().unwrap_or(target);
        let keep = target.starts_with("http") || file.is_empty() || shipped.contains(&file);
        if keep {
            c[0].to_owned()
        } else {
            c[1].to_owned()
        }
    })
    .into_owned()
}

fn build() -> Result<Bytes> {
    let entries = files()?
        .into_iter()
        .map(|(path, text)| (path, text.into_bytes()))
        .collect();
    zip::write(&entries).map(Bytes::from)
}

/// The archive, built on first use. A failure (a build without `skills/`, which `rust-embed`
/// would already refuse to compile) is kept as its message and answered `500` every time. `Bytes`,
/// so a download clones a reference count, not the archive.
static BUNDLE: LazyLock<Result<Bytes, String>> =
    LazyLock::new(|| build().map_err(|e| format!("{e:#}")));

/// `GET /skill/switchyard.zip` — reads no cookie or bearer.
pub async fn download() -> Response {
    match &*BUNDLE {
        Ok(bytes) => (
            [
                (header::CONTENT_TYPE, "application/zip"),
                (
                    header::CONTENT_DISPOSITION,
                    "attachment; filename=\"switchyard.zip\"",
                ),
                (header::CACHE_CONTROL, "no-cache"),
            ],
            bytes.clone(),
        )
            .into_response(),
        Err(e) => {
            tracing::error!(error = %e, "building the skill bundle failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_to_unshipped_docs_become_text() {
        let shipped = ["scripting.md"];
        let text = "see [the ref](scripting.md#state), [R7](roadmap.md#rozhodnutí-7), \
                    [Rune](https://rune-rs.github.io/) and [below](#errors)";
        assert_eq!(
            unlink(text, &shipped),
            "see [the ref](scripting.md#state), R7, [Rune](https://rune-rs.github.io/) and \
             [below](#errors)"
        );
    }

    #[test]
    fn the_skill_has_its_entry_point_and_the_version() -> Result<()> {
        let files = files()?;
        let skill = files.get("switchyard/SKILL.md").context("SKILL.md")?;
        assert!(skill.starts_with("---\nname: switchyard\n"), "{skill}");
        assert!(skill.contains(env!("CARGO_PKG_VERSION")));
        assert!(files.values().all(|t| !t.contains(VERSION_PLACEHOLDER)));
        assert!(files.contains_key("switchyard/reference/scripting.md"));
        Ok(())
    }

    /// Every relative link of the skill resolves to a file in the zip.
    #[test]
    fn every_relative_link_resolves() -> Result<()> {
        let files = files()?;
        let link = regex::Regex::new(r"\]\(([^)\s#]+)(#[^)\s]*)?\)")?;
        for (path, text) in &files {
            let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
            for c in link.captures_iter(text) {
                let target = &c[1];
                if target.starts_with("http") {
                    continue;
                }
                let mut parts: Vec<&str> = dir.split('/').collect();
                for seg in target.split('/') {
                    match seg {
                        ".." => {
                            parts.pop();
                        }
                        "." => {}
                        s => parts.push(s),
                    }
                }
                let resolved = parts.join("/");
                assert!(
                    files.contains_key(&resolved),
                    "{path}: link to {target} ({resolved}) not in the zip"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn every_host_binding_is_documented() -> Result<()> {
        let text: String = files()?.into_values().collect();
        for name in crate::script::bindings::BINDING_NAMES {
            assert!(text.contains(&format!("`{name}(")), "binding {name}");
        }
        Ok(())
    }

    #[test]
    fn the_archive_is_deterministic_and_rooted() -> Result<()> {
        let a = build()?;
        assert_eq!(a, build()?);
        let read = zip::read(&a)?;
        assert!(read.keys().all(|k| k.starts_with("switchyard/")));
        Ok(())
    }
}
