//! [`Source`] and its canonical names.

use serde::{Deserialize, Serialize};

/// Provenance of a fact.
///
/// Every edge and many derived node attributes carry this. Distinct
/// from confidence: `Source::Structure` facts have full confidence
/// but they're still labeled "Structure" to indicate they came from
/// the parser. `Source::Derived` facts may have full confidence too
/// (e.g., `in_degree` is just a count); the source label distinguishes
/// "how was this computed" from "how much do we trust it".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// Parsed directly from tree-sitter AST.
    Structure,
    /// Resolved via code analysis (e.g., call-graph construction,
    /// symbol resolution).
    Code,
    /// Computed at index time from other facts (e.g., `in_degree`,
    /// `is_unused`).
    Derived,
}

impl Source {
    /// Canonical snake_case name. Parallel to
    /// [`crate::NodeKind::name`].
    pub const fn name(self) -> &'static str {
        match self {
            Source::Structure => "structure",
            Source::Code => "code",
            Source::Derived => "derived",
        }
    }

    /// Inverse of [`Source::name`].
    pub fn from_name(name: &str) -> Result<Source, UnknownSource> {
        Ok(match name {
            "structure" => Source::Structure,
            "code" => Source::Code,
            "derived" => Source::Derived,
            _ => return Err(UnknownSource { given: name.into() }),
        })
    }
}

/// Every [`Source`] in declaration order.
pub const ALL_SOURCES: &[Source] = &[Source::Structure, Source::Code, Source::Derived];

/// Returned by [`Source::from_name`] when the given string does not
/// match any known source.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnknownSource {
    given: Box<str>,
}

impl UnknownSource {
    pub fn given(&self) -> &str {
        &self.given
    }
}

impl std::fmt::Display for UnknownSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unknown source: {:?}", self.given)
    }
}

impl std::error::Error for UnknownSource {}
