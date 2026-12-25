//! An integration branch holding commits the local default branch lacks.

use super::*;

impl IntegrationAheadOfLocalDefault {
    /// The command that resolves the leftover commits.
    pub(crate) fn reconcile_command(&self) -> String {
        format!(
            "aethyme broker advanced integration reconcile --upstream {} --dry-run",
            self.default_branch
        )
    }

    pub(super) fn verification_base(&self) -> VerificationBase {
        VerificationBase {
            source: VERIFIED_AGAINST_LOCAL_DEFAULT,
            reference: self.default_branch.clone(),
            commit: self.default_commit.clone(),
            fallback_reason: Some(format!(
                "no fetched default branch, and {} holds {} {} {} lacks (left by local \
                 promotion before it was removed); verified against {}, the branch sessions \
                 are cut from, instead. Resolve the leftover commits with `{}`",
                self.branch,
                self.ahead,
                if self.ahead == 1 { "commit" } else { "commits" },
                self.default_branch,
                self.default_branch,
                self.reconcile_command(),
            )),
        }
    }
}
