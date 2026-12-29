//! Tags (issue #53): a global store of labels for orientation in the UI — a tag selects nothing
//! (an endpoint lists its items explicitly) and is no part of any definition: outside the
//! version content, its hash and packs. An object carries tags by a loose `(kind, key) → tag`
//! assignment (`object_tags`), changed at once, never through a draft.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use super::Scope;
use super::slug::Slug;

/// One tag of the store. `color` is a background colour; `None` lets the UI pick its default
/// (the text colour is derived from it, never stored).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagDef {
    pub slug: Slug,
    pub name: String,
    pub description: String,
    pub color: Option<TagColor>,
}

/// `#rrggbb`, stored lowercase.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct TagColor(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("color {0:?} is not #rrggbb")]
pub struct TagColorError(pub String);

impl TagColor {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for TagColor {
    type Err = TagColorError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let hex = s.strip_prefix('#').unwrap_or("");
        if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
            Ok(Self(format!("#{}", hex.to_ascii_lowercase())))
        } else {
            Err(TagColorError(s.to_owned()))
        }
    }
}

/// What can carry tags: every kind the UI lists. The key is the object's slug (unique per kind
/// across every scope) — a runner's and a token's, which have no slug, is its id (canonical,
/// lowercase hyphenated); a plugin's its name; a scope variable's [`var_key`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TagKind {
    Service,
    ApiCall,
    Instance,
    Authorization,
    ExternalApp,
    Script,
    Command,
    Agent,
    Skill,
    Endpoint,
    Hook,
    Schedule,
    Runner,
    Token,
    Plugin,
    Var,
}

impl TagKind {
    pub const ALL: [TagKind; 16] = [
        TagKind::Service,
        TagKind::ApiCall,
        TagKind::Instance,
        TagKind::Authorization,
        TagKind::ExternalApp,
        TagKind::Script,
        TagKind::Command,
        TagKind::Agent,
        TagKind::Skill,
        TagKind::Endpoint,
        TagKind::Hook,
        TagKind::Schedule,
        TagKind::Runner,
        TagKind::Token,
        TagKind::Plugin,
        TagKind::Var,
    ];

    /// The wire and `object_tags.kind` value.
    pub fn as_str(self) -> &'static str {
        match self {
            TagKind::Service => "service",
            TagKind::ApiCall => "api_call",
            TagKind::Instance => "instance",
            TagKind::Authorization => "authorization",
            TagKind::ExternalApp => "external_app",
            TagKind::Script => "script",
            TagKind::Command => "command",
            TagKind::Agent => "agent",
            TagKind::Skill => "skill",
            TagKind::Endpoint => "endpoint",
            TagKind::Hook => "hook",
            TagKind::Schedule => "schedule",
            TagKind::Runner => "runner",
            TagKind::Token => "token",
            TagKind::Plugin => "plugin",
            TagKind::Var => "var",
        }
    }

    /// Whether the key is the object's id (a uuid) rather than its slug.
    pub fn keyed_by_id(self) -> bool {
        matches!(self, TagKind::Runner | TagKind::Token)
    }
}

/// The stored `object_tags.object_key` of a scope variable: `space:NAME` for the space,
/// `user:<owner uuid>:NAME` for a personal one — a name is unique only within its scope.
pub fn var_key(scope: &Scope, name: &str) -> String {
    match scope {
        Scope::Space => format!("space:{name}"),
        Scope::User(owner) => format!("user:{owner}:{name}"),
    }
}

impl fmt::Display for TagKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for TagKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        TagKind::ALL
            .into_iter()
            .find(|k| k.as_str() == s)
            .ok_or_else(|| format!("unknown tag kind {s:?}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_is_rrggbb_and_lowercased() {
        assert_eq!("#A0b1C2".parse::<TagColor>().unwrap().as_str(), "#a0b1c2");
        for bad in ["a0b1c2", "#abc", "#a0b1c2ff", "#g0b1c2", ""] {
            assert!(bad.parse::<TagColor>().is_err(), "{bad}");
        }
    }

    #[test]
    fn kind_round_trips_through_its_wire_name() {
        for k in TagKind::ALL {
            assert_eq!(k.as_str().parse::<TagKind>(), Ok(k));
            assert_eq!(serde_json::to_value(k).unwrap(), k.as_str());
        }
        assert!("tag".parse::<TagKind>().is_err());
        assert!(TagKind::Runner.keyed_by_id() && !TagKind::Hook.keyed_by_id());
        assert!(!TagKind::Var.keyed_by_id() && !TagKind::Plugin.keyed_by_id());
    }

    #[test]
    fn a_var_key_names_its_scope() {
        let owner = uuid::Uuid::nil();
        assert_eq!(var_key(&Scope::Space, "API_KEY"), "space:API_KEY");
        assert_eq!(
            var_key(&Scope::User(owner), "API_KEY"),
            "user:00000000-0000-0000-0000-000000000000:API_KEY"
        );
    }
}
