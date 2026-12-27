//! Looking up the closed cohort of a session.

use super::*;

impl Broker {
    /// Construct one complete cohort from the persisted path index. The full
    /// apply-time snapshot below remains the authority and detects any change
    /// since this revision-bound lookup.
    pub(crate) fn closed_artifact_checkout_cohort_for_session(
        &mut self,
        session_id: i64,
        worktree: &Path,
        deadline: Option<Instant>,
    ) -> Result<Option<ClosedArtifactCheckoutCohort>, BrokerOpError> {
        self.closed_artifact_checkout_cohort_for_session_mode(
            session_id,
            worktree,
            deadline,
            ClosedCohortPurpose::Reclaim,
        )
    }

    /// [`Self::closed_artifact_checkout_cohort_for_session`] for the
    /// retirement plan and archive cleanup a checkout compaction runs. It
    /// builds the same cohort; its ownership re-proof decisions are counted
    /// in their own lane ([`ClosedCohortPurpose::Retirement`]).
    pub(crate) fn closed_artifact_checkout_cohort_for_retirement(
        &mut self,
        session_id: i64,
        worktree: &Path,
        deadline: Option<Instant>,
    ) -> Result<Option<ClosedArtifactCheckoutCohort>, BrokerOpError> {
        self.closed_artifact_checkout_cohort_for_session_mode(
            session_id,
            worktree,
            deadline,
            ClosedCohortPurpose::Retirement,
        )
    }

    /// Whether every pending index change provably leaves this checkout's
    /// indexed rows correct: the last discovery lap completed, no row is
    /// unresolved, and no pending session's new or previously indexed path
    /// overlaps the checkout or shares its Git directory. Any doubt, including
    /// a path that cannot be resolved or more rows than the bound, is `false`.
    /// It never writes the index.
    pub(super) fn pending_cleanup_delta_spares_checkout(
        &mut self,
        canonical_path: &str,
        git_dir: Option<&Path>,
        deadline: Option<Instant>,
    ) -> Result<bool, BrokerOpError> {
        let Some(delta) = self.store().cleanup_cohort_pending_delta(
            crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
            CLEANUP_COHORT_SCAN_PAGE_SIZE,
        )?
        else {
            return Ok(false);
        };
        let Some(rows) = delta.rows else {
            return Ok(false);
        };
        // With nothing pending, an incomplete index means a lap restart that
        // the delta cannot describe.
        if !delta.lap_complete || delta.unresolved_rows != 0 || rows.is_empty() {
            return Ok(false);
        }
        let checkout = Path::new(canonical_path);
        let overlaps = |path: &Path| path.starts_with(checkout) || checkout.starts_with(path);
        let same_git_dir = |other: &Path| git_dir.is_some_and(|git_dir| git_dir == other);
        for row in &rows {
            if deadline_expired(deadline) {
                return Ok(false);
            }
            if let Some((raw, indexed_canonical, indexed_git_dir)) = &row.indexed
                && (overlaps(Path::new(raw))
                    || overlaps(Path::new(indexed_canonical))
                    || indexed_git_dir
                        .as_deref()
                        .is_some_and(|dir| same_git_dir(Path::new(dir))))
            {
                return Ok(false);
            }
            if let Some(raw) = &row.current_raw_path {
                let resolved = ResolvedWorktreePath::resolve(Path::new(raw));
                if !resolved.resolution_errors.is_empty()
                    || overlaps(Path::new(raw))
                    || overlaps(&resolved.canonical_or_raw)
                    || resolved.git_dir.as_deref().is_some_and(same_git_dir)
                {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    /// Read-only variant for explicit artifact-use marker review. An
    /// incomplete path index is a refusal here: planning must not advance or
    /// otherwise mutate the cleanup cohort index. See [`ClosedCohortPurpose`]
    /// for how its witness comparison differs from reclaim.
    pub(crate) fn closed_artifact_checkout_cohort_for_session_readonly(
        &mut self,
        session_id: i64,
        worktree: &Path,
        deadline: Option<Instant>,
    ) -> Result<ClosedArtifactCheckoutCohortResolution, BrokerOpError> {
        self.closed_artifact_checkout_cohort_for_session_detailed_mode(
            session_id,
            worktree,
            deadline,
            ClosedCohortPurpose::MarkerReview,
        )
    }
}
