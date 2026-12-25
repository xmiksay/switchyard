//! Plugins (roadmap Fáze 5, docs/plugins.md): a versioned manifest that bundles a pack, hook
//! presets, hooks and the installer's configuration. The built-in ones are the only source
//! ([`catalog`]); installing one proposes drafts of its objects with their provenance
//! (`versions.source_plugin_id`), approved like any other change — a plugin has no exception.

pub mod catalog;
pub mod manifest;

pub use catalog::{Catalog, CatalogEntry};
pub use manifest::{BaseUrlConfig, ConfigItem, Manifest, ManifestHook, TokenConfig};
