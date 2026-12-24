//! Where a definition lives (design §2): the one shared space, or one user's personal space.
//! Stored as `scope_kind` + nullable `owner_id`, with `CHECK ((scope_kind = 'space') =
//! (owner_id IS NULL))`.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Scope {
    Space,
    User(Uuid),
}

impl Scope {
    /// The `owner_id` column: `None` for the space.
    pub fn owner_id(&self) -> Option<Uuid> {
        match self {
            Scope::Space => None,
            Scope::User(id) => Some(*id),
        }
    }

    /// The `scope_kind` column.
    pub fn kind(&self) -> ScopeKind {
        match self {
            Scope::Space => ScopeKind::Space,
            Scope::User(_) => ScopeKind::Personal,
        }
    }

    pub fn from_owner(owner_id: Option<Uuid>) -> Self {
        owner_id.map_or(Scope::Space, Scope::User)
    }

    pub fn is_space(&self) -> bool {
        matches!(self, Scope::Space)
    }
}

/// The scope a caller names in a request body or query string. `Personal` always means the
/// caller's own personal space — nobody writes into somebody else's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ScopeKind {
    Space,
    #[default]
    Personal,
}

impl ScopeKind {
    /// The `scope_kind` column value.
    pub fn as_db(&self) -> &'static str {
        match self {
            ScopeKind::Space => "space",
            ScopeKind::Personal => "user",
        }
    }

    pub fn from_db(s: &str) -> Option<Self> {
        match s {
            "space" => Some(ScopeKind::Space),
            "user" => Some(ScopeKind::Personal),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            ScopeKind::Space => "space",
            ScopeKind::Personal => "personal",
        }
    }
}

impl fmt::Display for ScopeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ScopeKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "space" => Ok(ScopeKind::Space),
            "personal" => Ok(ScopeKind::Personal),
            other => Err(format!(
                "scope must be \"space\" or \"personal\", got {other:?}"
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_id_and_kind_agree() {
        let id = Uuid::new_v4();
        assert_eq!(Scope::Space.owner_id(), None);
        assert_eq!(Scope::User(id).owner_id(), Some(id));
        assert_eq!(Scope::from_owner(None), Scope::Space);
        assert_eq!(Scope::from_owner(Some(id)), Scope::User(id));
        assert_eq!(Scope::Space.kind().as_db(), "space");
        assert_eq!(Scope::User(id).kind().as_db(), "user");
    }

    #[test]
    fn scope_kind_parses_only_the_two_names() {
        assert_eq!("space".parse::<ScopeKind>(), Ok(ScopeKind::Space));
        assert_eq!("personal".parse::<ScopeKind>(), Ok(ScopeKind::Personal));
        assert!("user".parse::<ScopeKind>().is_err());
        assert_eq!(ScopeKind::from_db("user"), Some(ScopeKind::Personal));
        assert_eq!(ScopeKind::from_db("personal"), None);
    }
}
