//! The plugin manifest (`plugins/<name>/plugin.yaml`, docs/plugins.md): metadata, the
//! installer's configuration, hook presets and hooks, and an ordinary format-2 pack. Pure — the
//! catalog parses it, [`Manifest::validate`] checks it before anything is installed, and
//! [`Manifest::resolved_pack`] applies the non-secret parameters.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::{CredentialPlacement, Origin, Slug, Verify};
use crate::pack::{Pack, validate_credentials::looks_like_credential};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// The folder name and the prefix of every slug.
    pub plugin: String,
    /// `X.Y.Z`; compared only for equality.
    pub version: String,
    #[serde(default)]
    pub description: String,
    /// Plain text the UI shows on the plugin's page.
    #[serde(default)]
    pub setup: String,
    #[serde(default)]
    pub config: BTreeMap<String, ConfigItem>,
    /// Named templates of a hook's `verify` document.
    #[serde(default)]
    pub hook_presets: BTreeMap<String, Verify>,
    #[serde(default)]
    pub hooks: BTreeMap<String, ManifestHook>,
    pub pack: Pack,
}

/// One thing the installer configures.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ConfigItem {
    /// A space `token` authorization `<plugin>-<key>` for `instances`; its value is a secret
    /// given at install time, never in the manifest.
    Token(TokenConfig),
    /// A service's base URL (a self-hosted GitLab); also its origin allowlist.
    BaseUrl(BaseUrlConfig),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenConfig {
    #[serde(default = "default_header")]
    pub header_name: String,
    #[serde(default = "default_template")]
    pub value_template: String,
    /// `header` (default) or `path_prefix` (Rozhodnutí 5/O3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<String>,
    pub instances: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl TokenConfig {
    pub fn placement(&self) -> Option<CredentialPlacement> {
        match self.placement.as_deref() {
            None => Some(CredentialPlacement::Header),
            Some(p) => CredentialPlacement::parse(p),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BaseUrlConfig {
    pub service: String,
    pub default: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestHook {
    pub preset: String,
    /// Headers kept besides the preset's own.
    #[serde(default)]
    pub headers: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

fn default_header() -> String {
    "Authorization".to_owned()
}

fn default_template() -> String {
    "Bearer {token}".to_owned()
}

impl Manifest {
    pub fn parse(yaml: &str) -> Result<Self, String> {
        serde_norway::from_str(yaml).map_err(|e| format!("not a plugin manifest: {e}"))
    }

    /// `<plugin>` or `<plugin>-…`.
    pub fn owns_slug(&self, slug: &str) -> bool {
        slug == self.plugin
            || slug
                .strip_prefix(self.plugin.as_str())
                .is_some_and(|rest| rest.starts_with('-'))
    }

    /// The space authorization config `key` creates.
    pub fn authorization_slug(&self, key: &str) -> String {
        format!("{}-{key}", self.plugin)
    }

    /// Hook `name`'s `verify` document: its preset with the hook's extra headers, normalized.
    pub fn hook_verify(&self, name: &str) -> Result<Verify, Vec<String>> {
        let hook = self
            .hooks
            .get(name)
            .ok_or_else(|| vec![format!("hook {name:?} is not in the manifest")])?;
        let mut verify = self
            .hook_presets
            .get(&hook.preset)
            .cloned()
            .ok_or_else(|| vec![format!("hook {name:?}: no preset {:?}", hook.preset)])?;
        verify.headers.extend(hook.headers.iter().cloned());
        verify.normalize()
    }

    /// The pack with the `base_url` parameters applied (`params[key]`, else the default).
    pub fn resolved_pack(&self, params: &BTreeMap<String, String>) -> Result<Pack, Vec<String>> {
        let mut errors = Vec::new();
        for key in params.keys() {
            if !matches!(self.config.get(key), Some(ConfigItem::BaseUrl(_))) {
                errors.push(format!("{key:?} is not a parameter of this plugin"));
            }
        }
        let mut pack = self.pack.clone();
        for (key, item) in &self.config {
            let ConfigItem::BaseUrl(c) = item else {
                continue;
            };
            let value = params.get(key).unwrap_or(&c.default);
            match base_origin(value) {
                Ok(origin) => {
                    if let Some(svc) = pack.services.get_mut(&c.service) {
                        svc.base_url = value.trim_end_matches('/').to_owned();
                        svc.origin_allowlist = BTreeSet::from([origin.to_string()]);
                    }
                }
                Err(e) => errors.push(format!("{key}: {e}")),
            }
        }
        if errors.is_empty() {
            Ok(pack)
        } else {
            Err(errors)
        }
    }

    /// Every problem with the manifest found in `folder`, at once.
    pub fn validate(&self, folder: &str) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();
        if self.plugin != folder {
            errors.push(format!(
                "plugin {:?} must equal its folder {folder:?}",
                self.plugin
            ));
        }
        if self.plugin.parse::<Slug>().is_err() {
            errors.push(format!("plugin {:?} is not a valid slug", self.plugin));
        }
        if !is_version(&self.version) {
            errors.push(format!("version {:?} is not X.Y.Z", self.version));
        }
        self.check_slugs(&mut errors);
        if let Err(problems) = crate::pack::validate(&self.pack) {
            errors.extend(problems.iter().map(|p| format!("pack: {p}")));
        }
        // What `pack::validate` leaves to the import: every param must convert (a script param
        // is never an `object`, so a normalizer takes its event as JSON text).
        let params = self
            .pack
            .api_calls
            .iter()
            .flat_map(|(k, c)| c.params.iter().map(move |p| (k, p)))
            .chain(
                self.pack
                    .scripts
                    .iter()
                    .flat_map(|(k, s)| s.params.iter().map(move |p| (k, p))),
            );
        for (owner, param) in params {
            if let Err(e) = crate::pack::convert::param_from_pack(param) {
                errors.push(format!("pack: {owner:?}: {e}"));
            }
        }
        if !self.pack.commands.is_empty() {
            errors.push("pack: a plugin carries no commands".to_owned());
        }
        for (name, preset) in &self.hook_presets {
            if let Err(problems) = preset.clone().normalize() {
                errors.extend(problems.iter().map(|p| format!("preset {name:?}: {p}")));
            }
        }
        for name in self.hooks.keys() {
            if let Err(problems) = self.hook_verify(name) {
                errors.extend(problems.iter().map(|p| format!("hook {name:?}: {p}")));
            }
        }
        self.check_config(&mut errors);
        if let Err(problems) = self.resolved_pack(&BTreeMap::new()) {
            errors.extend(problems);
        }
        if let Ok(value) = serde_json::to_value(self) {
            credential_leaves(&value, "", &mut errors);
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    fn check_slugs(&self, errors: &mut Vec<String>) {
        let p = &self.pack;
        let named = [
            ("service", p.services.keys().collect::<Vec<_>>()),
            ("api_call", p.api_calls.keys().collect()),
            ("instance", p.instances.keys().collect()),
            ("script", p.scripts.keys().collect()),
            ("endpoint", p.endpoints.keys().collect()),
            ("hook", self.hooks.keys().collect()),
        ];
        for (kind, slugs) in named {
            for slug in slugs {
                if !self.owns_slug(slug) {
                    errors.push(format!(
                        "{kind} {slug:?} must be {0:?} or start with \"{0}-\"",
                        self.plugin
                    ));
                }
                if slug.parse::<Slug>().is_err() {
                    errors.push(format!("{kind} {slug:?} is not a valid slug"));
                }
            }
        }
    }

    fn check_config(&self, errors: &mut Vec<String>) {
        let mut tokened: BTreeSet<&String> = BTreeSet::new();
        for (key, item) in &self.config {
            if self.authorization_slug(key).parse::<Slug>().is_err() {
                errors.push(format!("config {key:?} does not make a valid slug"));
            }
            match item {
                ConfigItem::Token(t) => {
                    match t.placement() {
                        None => errors.push(format!(
                            "config {key:?}: placement must be header or path_prefix"
                        )),
                        Some(CredentialPlacement::PathPrefix) => {
                            if let Some(problem) =
                                CredentialPlacement::path_template_problem(&t.value_template)
                            {
                                errors.push(format!("config {key:?}: {problem}"));
                            }
                        }
                        Some(CredentialPlacement::Header) => {
                            if ::http::HeaderName::try_from(t.header_name.as_str()).is_err() {
                                errors.push(format!("config {key:?}: invalid header_name"));
                            }
                        }
                    }
                    if t.instances.is_empty() {
                        errors.push(format!("config {key:?} names no instance"));
                    }
                    for i in &t.instances {
                        if !self.pack.instances.contains_key(i) {
                            errors
                                .push(format!("config {key:?}: instance {i:?} is not in the pack"));
                        }
                        if !tokened.insert(i) {
                            errors.push(format!("instance {i:?} is in two token configs"));
                        }
                    }
                }
                ConfigItem::BaseUrl(c) => {
                    if !self.pack.services.contains_key(&c.service) {
                        errors.push(format!(
                            "config {key:?}: service {:?} is not in the pack",
                            c.service
                        ));
                    }
                }
            }
        }
    }
}

/// The origin of a base URL parameter: `http(s)`, no userinfo, query or fragment.
fn base_origin(value: &str) -> Result<Origin, String> {
    let url = url::Url::parse(value).map_err(|e| format!("{value:?} is not a URL: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!("{value:?} is not http(s)"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("a base URL carries no credentials".to_owned());
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("a base URL has no query or fragment".to_owned());
    }
    Origin::of(&url).map_err(|e| e.to_string())
}

fn is_version(v: &str) -> bool {
    let parts: Vec<&str> = v.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 9 && p.bytes().all(|b| b.is_ascii_digit()))
}

/// The backstop of plugins.md: no string anywhere in the manifest looks like a credential.
fn credential_leaves(value: &Value, at: &str, errors: &mut Vec<String>) {
    match value {
        Value::String(s) if looks_like_credential(s) => {
            errors.push(format!(
                "{at}: looks like a credential; a plugin never carries one"
            ));
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                credential_leaves(item, &format!("{at}/{i}"), errors);
            }
        }
        Value::Object(map) => {
            for (k, v) in map {
                credential_leaves(v, &format!("{at}/{k}"), errors);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
#[path = "manifest_tests.rs"]
mod tests;
