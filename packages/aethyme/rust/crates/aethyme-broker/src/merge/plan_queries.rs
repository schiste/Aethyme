//! Questions a submission plan answers about its commits.

use super::*;

impl SubmissionPlan {
    pub(crate) fn pending_owned_commit_ids(&self) -> Vec<String> {
        self.commits
            .iter()
            .filter(|commit| {
                commit.ownership == SubmissionCommitOwnership::SessionOwned
                    && commit.integration_state == SubmissionIntegrationState::Pending
            })
            .map(|commit| commit.commit.clone())
            .collect()
    }

    pub(crate) fn preservation_commit_ids(&self) -> Vec<String> {
        let pending = self.pending_owned_commit_ids();
        if !pending.is_empty() {
            return pending;
        }
        self.commits
            .iter()
            .filter(|commit| {
                commit.ownership == SubmissionCommitOwnership::Ambiguous
                    || commit.integration_state == SubmissionIntegrationState::Ambiguous
            })
            .map(|commit| commit.commit.clone())
            .collect()
    }

    pub(crate) fn automatic_repair_upstream(&self) -> Result<Option<String>, String> {
        if !self.safe {
            return Err(if self.warnings.is_empty() {
                "submission provenance is ambiguous".into()
            } else {
                self.warnings.join("; ")
            });
        }

        let Some(first_pending) = self.commits.iter().position(|commit| {
            commit.ownership == SubmissionCommitOwnership::SessionOwned
                && commit.integration_state == SubmissionIntegrationState::Pending
        }) else {
            return Ok(None);
        };
        let pending = &self.commits[first_pending..];
        if pending.iter().any(|commit| {
            commit.ownership != SubmissionCommitOwnership::SessionOwned
                || commit.integration_state != SubmissionIntegrationState::Pending
        }) {
            return Err(
                "pending session commits are interleaved with already integrated or inherited commits"
                    .into(),
            );
        }

        let first = &pending[0];
        if first.parents.len() != 1 {
            return Err(format!(
                "pending commit {} has {} parents; automatic repair supports only a linear pending suffix",
                first.commit,
                first.parents.len()
            ));
        }
        for commits in pending.windows(2) {
            if commits[1].parents.len() != 1 || commits[1].parents[0] != commits[0].commit {
                return Err(format!(
                    "pending commit {} does not directly follow {}; automatic repair supports only a linear pending suffix",
                    commits[1].commit, commits[0].commit
                ));
            }
        }
        Ok(first.parents.first().cloned())
    }
}

impl SubmissionReplay {
    pub(crate) fn retains_source_history(&self) -> bool {
        self.history_parent.is_some()
    }
}
