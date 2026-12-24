//! The limits of a landing search.

use super::*;

pub(super) fn landing_search_budget_expired(detail: impl std::fmt::Display) -> BrokerOpError {
    BrokerOpError::RepresentationUnavailable {
        reason: format!("landing search stopped at the time budget {detail}"),
    }
}

#[cfg(test)]
pub(super) fn find_landing_with_limits(
    repo: &GitRepo,
    content: &SessionContent,
    branch_tip: &str,
    cap: usize,
    deadline: Instant,
    query_budget: usize,
    candidate_list_byte_budget: usize,
) -> Result<LandingSearch, BrokerOpError> {
    find_landing_with_limits_cached(
        repo,
        content,
        branch_tip,
        cap,
        LandingSearchLimits {
            deadline,
            query_budget,
            candidate_list_byte_budget,
        },
        &mut Default::default(),
    )
}
