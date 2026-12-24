//! Tags are labels for finding things (design §2). They select nothing: since roadmap 2b an
//! endpoint is an explicit list of items, and tag expressions are gone.

use super::slug::Slug;

/// A tag is just a validated name; wrapping [`Slug`] keeps it from being confused with a `Slug`
/// referring to a service or api_call.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Tag(pub Slug);
