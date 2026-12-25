//! What landed on the default branch, and whether cleanup is safe.

use super::*;

impl Broker {
    /// Where `head`'s work landed on the fetched default branch, in a
    /// repository that does not promote. `None` in a promoting repository,
    /// without a fetched default branch, when the branch does not hold every
    /// path the session changed, or when the session changed nothing.
    ///
    /// `known` is the landing already found on `searched` targets, which are
    /// asked in turn and the first holding the work answers: a default branch
    /// among them with no landing found holds nothing, and is not searched
    /// again.
    pub(crate) fn default_branch_landing(
        &self,
        head: &str,
        known: Option<&(String, crate::LandingEvidence, Option<String>)>,
        searched: &[String],
    ) -> Result<Option<DefaultBranchLanding>, BrokerOpError> {
        let Some((reference, tip)) = self.upstream_verification_head() else {
            return Ok(None);
        };
        let found = match known {
            Some((target, evidence, landed_by)) if *target == tip => {
                Some((*evidence, landed_by.clone()))
            }
            None if searched.contains(&tip) => None,
            _ => {
                let _span = crate::phase_telemetry::span("default_branch_landing");
                self.landing_on_delivery_targets(head, std::slice::from_ref(&tip))?
                    .map(|(_, evidence, landed_by)| (evidence, landed_by))
            }
        };
        // A head that changes nothing has landed nothing: whether its commits
        // may be left behind is the remote-durability question `finish`
        // already asks of a no-net session, not a delivery.
        let Some(landed_by) = found
            .filter(|(evidence, _)| *evidence != crate::LandingEvidence::NoNetChange)
            .map(|(_, landed_by)| landed_by)
        else {
            return Ok(None);
        };
        let landing = DefaultBranchLanding {
            reference,
            tip,
            landed_by,
        };
        // The search above compares the net diff. That is not enough to
        // stand in for the unpushed and unsubmitted guards: a later commit
        // that restored a path, or deleted a file an earlier one added,
        // leaves the net diff matching while its own change exists only
        // here. The landing must account for every commit.
        Ok(self.landing_covers(&landing, head)?.then_some(landing))
    }

    /// Whether `commit`'s every commit is accounted for by `landing`: it is
    /// on the default branch, or the landing commit holds `commit`'s content
    /// on every path any session commit since the default branch touched --
    /// including a path a later commit restored to its base state.
    pub(crate) fn landing_covers(
        &self,
        landing: &DefaultBranchLanding,
        commit: &str,
    ) -> Result<bool, BrokerOpError> {
        if self.repo.is_ancestor_checked(commit, &landing.tip)? {
            return Ok(true);
        }
        let Some(landed_by) = landing.landed_by.as_deref() else {
            return Ok(false);
        };
        let _span = crate::phase_telemetry::span("default_branch_landing_coverage");
        let base = self.repo.merge_base(commit, &landing.tip)?;
        let touched = self.repo.paths_touched_between(&base, commit)?;
        Ok(self.repo.paths_equal(landed_by, commit, &touched)?)
    }

    pub(in super::super) fn finish_cleanup_safe(
        &self,
        session_id: i64,
        worktree_path: &Path,
        dirty_paths: &[String],
    ) -> Result<bool, BrokerOpError> {
        if worktree_path == self.main_root.as_path()
            || !worktree_path.exists()
            || !dirty_paths.is_empty()
        {
            return Ok(false);
        }
        Ok(matches!(
            self.cleanup_eligibility(session_id, worktree_path)?,
            (CleanupDisposition::Eligible, _, _)
        ))
    }

    pub(in super::super) fn submitted_head_is_represented_on(
        &self,
        session_id: i64,
        session_head: &str,
        target_head: &str,
    ) -> Result<bool, BrokerOpError> {
        // The queue is read once per call, and this is called once per live
        // session from `promoted_conflicts`, which is on `status`. It used to
        // select a few candidate rows by identity and only then shell out; the
        // selection is pure string work, so doing it before the query keeps
        // `git merge-base` off the common path entirely.
        //
        // `is_ancestor` is a subprocess, so it is only reached for an entry
        // that actually claims to represent this exact (session, head) — at
        // most one or two rows, rather than one call per queue entry.
        let candidate = self
            .store
            .latest_representation_for_session(session_id, session_head)?;
        let Some(promotion) = candidate else {
            return Ok(false);
        };
        Ok(self.repo.is_ancestor(&promotion, target_head))
    }
}
