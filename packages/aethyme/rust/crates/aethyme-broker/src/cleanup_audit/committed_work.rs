//! Classifying the committed work of a checkout.

use super::*;

impl Broker {
    pub(super) fn classify_committed(
        &self,
        head: &str,
        target: &AuditTarget,
        landing_cache: &mut LandingVerdictCache,
    ) -> CommittedWork {
        let result = (|| -> Result<CommittedWork, BrokerOpError> {
            if let Some((evidence, landed_by)) =
                self.landing_evidence(head, &target.proof_commit, landing_cache)?
            {
                return Ok(CommittedWork::InTarget {
                    evidence,
                    landed_by,
                });
            }
            let mut refs = Vec::new();
            let others = [
                (&target.local_ref, &target.local_commit),
                (&target.integration_ref, &target.integration_commit),
            ];
            for (name, commit) in others {
                if let Some(commit) = commit
                    && commit != &target.proof_commit
                    && self
                        .landing_evidence(head, commit, landing_cache)?
                        .is_some()
                {
                    refs.push(name.clone());
                }
            }
            if !refs.is_empty() {
                return Ok(CommittedWork::IntegrationOnly { refs });
            }
            // Local remote-tracking refs only; nothing is fetched. The cleanup
            // plan separately verifies such a ref is current before relying on
            // it, and removal still requires the plan to agree.
            let remote_refs = self.repo_handle().remote_refs_containing(head);
            if !remote_refs.is_empty() {
                return Ok(CommittedWork::RemoteBranchOnly { refs: remote_refs });
            }
            let unique = self
                .repo_handle()
                .patch_unique_commit_count(&target.proof_commit, head)?;
            Ok(CommittedWork::WorktreeOnly {
                unique_commits: unique,
            })
        })();
        result.unwrap_or_else(|error| CommittedWork::Unknown {
            reason: error.to_string(),
        })
    }

    /// The worst verdict over a checkout's head and its branch tip, which can
    /// diverge when the checkout is detached.
    pub(super) fn classify_heads(
        &self,
        heads: &[&str],
        target: &AuditTarget,
        landing_cache: &mut LandingVerdictCache,
    ) -> Option<CommittedWork> {
        let mut seen = BTreeSet::new();
        heads
            .iter()
            .filter(|head| seen.insert(**head))
            .map(|head| self.classify_committed(head, target, landing_cache))
            .max_by_key(CommittedWork::severity)
    }
}
