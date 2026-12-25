//! The built-in plugins: `plugins/<name>/plugin.yaml` of this repository, embedded into the binary
//! by `rust-embed` (read from disk in debug builds, like the SPA). The only source of plugins in
//! Fáze 5 — no URL, git or registry import.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use rust_embed::RustEmbed;

use super::manifest::Manifest;

#[derive(RustEmbed)]
#[folder = "plugins"]
struct Files;

/// One built-in plugin: its manifest and the YAML it came from.
#[derive(Debug, Clone)]
pub struct CatalogEntry {
    pub manifest: Manifest,
    pub yaml: String,
}

/// Every built-in plugin that parses and validates, by name; the broken ones (a bug CI catches:
/// `catalog_tests`) with their problems.
#[derive(Debug, Clone, Default)]
pub struct Catalog {
    pub entries: BTreeMap<String, CatalogEntry>,
    pub broken: BTreeMap<String, Vec<String>>,
}

impl Catalog {
    pub fn get(&self, name: &str) -> Option<&CatalogEntry> {
        self.entries.get(name)
    }
}

static SHARED: LazyLock<Catalog> = LazyLock::new(load);

/// The catalog, read once per process.
pub fn shared() -> &'static Catalog {
    &SHARED
}

/// Reads the embedded `plugins/*/plugin.yaml`.
pub fn load() -> Catalog {
    let mut catalog = Catalog::default();
    for path in Files::iter() {
        let Some(name) = path.strip_suffix("/plugin.yaml") else {
            continue;
        };
        if name.contains('/') {
            continue;
        }
        let Some(file) = Files::get(&path) else {
            continue;
        };
        let parsed = std::str::from_utf8(&file.data)
            .map_err(|_| vec!["plugin.yaml is not UTF-8".to_owned()])
            .and_then(|yaml| {
                let manifest = Manifest::parse(yaml).map_err(|e| vec![e])?;
                manifest.validate(name)?;
                Ok(CatalogEntry {
                    manifest,
                    yaml: yaml.to_owned(),
                })
            });
        match parsed {
            Ok(entry) => {
                catalog.entries.insert(name.to_owned(), entry);
            }
            Err(problems) => {
                tracing::error!(
                    plugin = name,
                    ?problems,
                    "a built-in plugin does not validate"
                );
                catalog.broken.insert(name.to_owned(), problems);
            }
        }
    }
    catalog
}

#[cfg(test)]
#[path = "catalog_tests.rs"]
mod tests;
