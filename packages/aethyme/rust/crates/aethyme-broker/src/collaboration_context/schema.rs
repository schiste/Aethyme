//! The limits of a selection budget.

use super::*;

impl ReasonKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PathOverlap => "path_overlap",
            Self::BriefScopeRef => "brief_scope_ref",
            Self::ImpactEdge => "impact_edge",
            Self::SameDirectory => "same_directory",
        }
    }
}

/// Unit tests lower the candidate cap so a handful of captures reach it.
pub(super) fn candidate_limit() -> usize {
    if cfg!(test) { 3 } else { MAX_CANDIDATES }
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            max_items: 8,
            max_brief_tokens: 600,
            max_matched_paths: 8,
            max_bytes: 64 * 1024,
        }
    }
}

impl Budget {
    pub(super) fn check(&self) -> Result<(), ContextError> {
        let within = (1..=MAX_ITEMS_LIMIT).contains(&self.max_items)
            && self.max_brief_tokens <= MAX_BRIEF_TOKENS_LIMIT
            && (1..=MAX_MATCHED_PATHS_LIMIT).contains(&self.max_matched_paths)
            && (1024..=MAX_BYTES_LIMIT).contains(&self.max_bytes);
        if within {
            Ok(())
        } else {
            Err(ContextError::BudgetOutOfRange { budget: *self })
        }
    }
}
