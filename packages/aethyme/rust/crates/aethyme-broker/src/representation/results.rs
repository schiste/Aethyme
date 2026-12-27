//! Reading a search result.

use super::*;

impl LandingSearch {
    pub fn landing(&self) -> Option<&Landing> {
        match &self.outcome {
            LandingOutcome::Landed(landing) => Some(landing),
            _ => None,
        }
    }

    /// A session is closable when its work landed, or when it produced nothing
    /// the branch does not already hold.
    pub fn represented(&self) -> bool {
        matches!(
            self.outcome,
            LandingOutcome::Landed(_) | LandingOutcome::NothingToRepresent
        )
    }
}

impl Default for LandingSearchProfile {
    fn default() -> Self {
        Self {
            candidate_cap: DEFAULT_SEARCH_CAP,
            algorithm_version: LANDING_SEARCH_ALGORITHM_VERSION,
        }
    }
}

impl LandingVerdict {
    pub fn is_landed(&self) -> bool {
        matches!(self, LandingVerdict::Landed { .. })
    }
}
