//! Errors for names that match no variant.

/// Returned by [`EdgeKind::from_name`](super::EdgeKind::from_name) when the given string does not
/// match any known edge kind. Mirrors
/// [`crate::kinds::UnknownNodeKind`] in shape.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnknownEdgeKind {
    pub(super) given: Box<str>,
}

impl UnknownEdgeKind {
    /// The string the caller passed that did not match any edge kind.
    pub fn given(&self) -> &str {
        &self.given
    }
}

impl std::fmt::Display for UnknownEdgeKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unknown edge kind: {:?}", self.given)
    }
}

impl std::error::Error for UnknownEdgeKind {}

/// Returned by [`EdgeKindCategory::from_name`](super::EdgeKindCategory::from_name) when the given string
/// does not match any known category.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnknownEdgeKindCategory {
    pub(super) given: Box<str>,
}

impl UnknownEdgeKindCategory {
    /// The string the caller passed that did not match any category.
    pub fn given(&self) -> &str {
        &self.given
    }
}

impl std::fmt::Display for UnknownEdgeKindCategory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unknown edge kind category: {:?}", self.given)
    }
}

impl std::error::Error for UnknownEdgeKindCategory {}
