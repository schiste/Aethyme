//! Errors for names that match no variant.

/// Returned by [`NodeKind::from_name`](super::NodeKind::from_name) when the given string does not
/// match any known node kind. Carries the rejected string so the caller
/// can produce informative diagnostics without re-passing the input.
///
/// The field is `Box<str>` rather than `String` for memory compactness
/// (16 bytes vs. 24 on 64-bit). Construction is cheap because the input
/// is typically a borrowed `&str` from an outer parse loop; we own a
/// copy here so the error can outlive the input.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnknownNodeKind {
    pub(super) given: Box<str>,
}

impl UnknownNodeKind {
    /// The string the caller passed that did not match any node kind.
    pub fn given(&self) -> &str {
        &self.given
    }
}

impl std::fmt::Display for UnknownNodeKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unknown node kind: {:?}", self.given)
    }
}

impl std::error::Error for UnknownNodeKind {}

/// Returned by [`NodeKindCategory::from_name`](super::NodeKindCategory::from_name) when the given string
/// does not match any known category. Mirrors [`UnknownNodeKind`] in
/// shape; see that type's docs for the rationale.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnknownNodeKindCategory {
    pub(super) given: Box<str>,
}

impl UnknownNodeKindCategory {
    /// The string the caller passed that did not match any category.
    pub fn given(&self) -> &str {
        &self.given
    }
}

impl std::fmt::Display for UnknownNodeKindCategory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unknown node kind category: {:?}", self.given)
    }
}

impl std::error::Error for UnknownNodeKindCategory {}
