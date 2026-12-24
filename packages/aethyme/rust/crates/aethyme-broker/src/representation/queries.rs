//! Small questions about content and evidence.

use super::*;

pub(super) fn landing_query_count(candidate_count: usize, path_count: usize) -> Option<usize> {
    candidate_count
        .checked_add(1)? // the session-base comparison
        .checked_mul(path_count)
}

impl SessionContent {
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }
}

impl ContentVerdict {
    pub fn is_present(&self) -> bool {
        matches!(self, ContentVerdict::Present)
    }
}

impl LandingEvidence {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ancestry => "ancestry",
            Self::Content => "content",
            Self::PatchEquivalent => "patch equivalence",
            Self::NoNetChange => "no net change",
        }
    }
}
