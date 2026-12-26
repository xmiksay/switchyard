//! Plugins (roadmap Fáze 5, docs/plugins.md): a versioned manifest that bundles a pack, hook
//! presets, hooks and the installer's configuration. The built-in ones are the only source
//! ([`catalog`]); installing one ([`apply`]) proposes drafts of its objects with their provenance
//! (`versions.source_plugin_id`), approved like any other change — a plugin has no exception.
//! [`uninstall`] tombstones them by that provenance.

mod apply;
pub mod catalog;
mod conflicts;
mod hooks;
pub mod manifest;
mod manifest_check;
mod plan;
mod report;
mod status;
mod uninstall;

pub use apply::apply;
pub use catalog::{Catalog, CatalogEntry};
pub use manifest::{BaseUrlConfig, ConfigItem, Manifest, ManifestHook, TokenConfig};
pub use report::{
    ApplyInput, ApplyReport, Change, Conflict, ObjectChange, PluginError, SecretInput,
    UninstallReport,
};
pub use status::{ObjectState, PluginObject, has_value, missing_config, objects};
pub use uninstall::uninstall;
