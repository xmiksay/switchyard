//! The parts of [`Manifest::validate`] about what the pack may hold: slugs under the plugin's
//! prefix, the installer's configuration, and the kinds a plugin never carries — commands, and
//! (Fáze 10, Rozhodnutí 10) agents and skills, which are standalone definitions an admin owns.
//! Split from `manifest.rs` to keep it under the line cap.

use std::collections::BTreeSet;

use crate::model::{CredentialPlacement, Slug};

use super::manifest::{ConfigItem, Manifest};

impl Manifest {
    /// Every script of a plugin has an `output_schema` (Fáze 10): a handler builds on its shape.
    pub(super) fn check_script_schemas(&self, errors: &mut Vec<String>) {
        for (slug, script) in &self.pack.scripts {
            if script.output_schema.is_none() {
                errors.push(format!("pack: script {slug:?} needs an output_schema"));
            }
        }
    }

    /// Kinds a plugin never carries: they were silently dropped on install before Fáze 10.
    pub(super) fn check_kinds(&self, errors: &mut Vec<String>) {
        let p = &self.pack;
        if !p.commands.is_empty() {
            errors.push("pack: a plugin carries no commands".to_owned());
        }
        if !p.agents.is_empty() || !p.skills.is_empty() {
            errors.push(
                "pack: a plugin carries no agents or skills (they are standalone definitions; \
                 ship an example pack instead)"
                    .to_owned(),
            );
        }
    }

    pub(super) fn check_slugs(&self, errors: &mut Vec<String>) {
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

    pub(super) fn check_config(&self, errors: &mut Vec<String>) {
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
