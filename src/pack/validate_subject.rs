//! Which definition a pack rule's [`ValidationError`] is about (#88): the Errors section lists a
//! broken rule under its object, the way a save already names it.

use crate::model::TagKind;

use super::ValidationError;

/// The definition kind a pack section (`services`, `api_calls`, …) holds.
fn section_kind(section: &str) -> Option<TagKind> {
    Some(match section {
        "services" => TagKind::Service,
        "api_calls" => TagKind::ApiCall,
        "instances" => TagKind::Instance,
        "scripts" => TagKind::Script,
        "commands" => TagKind::Command,
        "skills" => TagKind::Skill,
        "agents" => TagKind::Agent,
        "endpoints" => TagKind::Endpoint,
        _ => return None,
    })
}

impl ValidationError {
    /// The kind and slug of the definition this error is about; `None` for one about the pack
    /// as a whole (its version).
    pub fn subject(&self) -> Option<(TagKind, &str)> {
        match self {
            Self::UnsupportedVersion { .. } => None,
            Self::Slug { location, .. } | Self::Credential { location, .. } => {
                let (section, slug) = location.split_once('.')?;
                Some((section_kind(section)?, slug))
            }
            Self::Service { slug, .. } => Some((TagKind::Service, slug)),
            Self::ApiCall { slug, .. } => Some((TagKind::ApiCall, slug)),
            Self::Instance { slug, .. } => Some((TagKind::Instance, slug)),
            Self::Script { slug, .. } => Some((TagKind::Script, slug)),
            Self::Command { slug, .. } => Some((TagKind::Command, slug)),
            Self::Skill { slug, .. } => Some((TagKind::Skill, slug)),
            Self::Agent { slug, .. } => Some((TagKind::Agent, slug)),
            Self::Endpoint { slug, .. } => Some((TagKind::Endpoint, slug)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_error_names_its_definition() {
        let message = String::new;
        assert_eq!(
            ValidationError::Script {
                slug: "s".into(),
                message: message()
            }
            .subject(),
            Some((TagKind::Script, "s"))
        );
        assert_eq!(
            ValidationError::Slug {
                location: "api_calls.Bad Slug".into(),
                message: message()
            }
            .subject(),
            Some((TagKind::ApiCall, "Bad Slug"))
        );
        assert_eq!(
            ValidationError::Credential {
                location: "services.crm".into(),
                field: "default_headers".into()
            }
            .subject(),
            Some((TagKind::Service, "crm"))
        );
        assert_eq!(
            ValidationError::Slug {
                location: "nowhere".into(),
                message: message()
            }
            .subject(),
            None
        );
        assert_eq!(
            ValidationError::UnsupportedVersion {
                found: 1,
                expected: 2
            }
            .subject(),
            None
        );
    }
}
