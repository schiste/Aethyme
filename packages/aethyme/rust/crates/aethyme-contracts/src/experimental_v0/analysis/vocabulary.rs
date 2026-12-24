//! The closed vocabularies of an envelope and their wire names.

use super::*;

impl Operation {
    pub fn as_str(self) -> &'static str {
        OPERATIONS[self as usize]
    }

    pub(super) fn parse(text: &str) -> Option<Self> {
        Some(match OPERATIONS.iter().position(|op| *op == text)? {
            0 => Self::ResolveSymbol,
            1 => Self::FindReferences,
            2 => Self::DescribeChange,
            _ => Self::ExplainImpact,
        })
    }

    /// Operations that compare a base with a candidate.
    pub fn is_comparison(self) -> bool {
        matches!(self, Self::DescribeChange | Self::ExplainImpact)
    }
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Partial => "partial",
            Self::Truncated => "truncated",
            Self::Stale => "stale",
            Self::Unavailable => "unavailable",
            Self::Incompatible => "incompatible",
        }
    }
}
