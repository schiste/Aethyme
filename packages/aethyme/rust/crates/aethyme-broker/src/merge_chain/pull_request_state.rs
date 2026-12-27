//! What a pull request's state says.

use super::*;

impl PullRequestState {
    pub(super) fn merged(&self) -> bool {
        self.state.eq_ignore_ascii_case("MERGED")
    }

    pub(super) fn closed(&self) -> bool {
        self.state.eq_ignore_ascii_case("CLOSED")
    }

    pub(super) fn merge_sha(&self) -> Option<&str> {
        self.merge_commit.as_ref().map(|commit| commit.oid.as_str())
    }
}
