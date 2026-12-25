//! Refusing to remove a checkout a live session uses.

use super::*;

impl Broker {
    // Reuse one ownership observation across a full plan instead of opening
    // the session table and canonicalizing every live path per closed row.
    // Apply takes a fresh observation under the lifecycle claim.
    pub(crate) fn cleanup_live_checkout_snapshot(
        &self,
        deadline: Option<std::time::Instant>,
    ) -> Result<Vec<(i64, crate::auto_cleanup::ResolvedWorktreePath)>, BrokerOpError> {
        self.cleanup_live_checkout_snapshot_until(deadline)?
            .ok_or_else(|| BrokerOpError::RepresentationUnavailable {
                reason: "live checkout ownership observation exceeded its deadline".into(),
            })
    }

    pub(super) fn cleanup_live_checkout_snapshot_until(
        &self,
        deadline: Option<std::time::Instant>,
    ) -> Result<Option<Vec<(i64, crate::auto_cleanup::ResolvedWorktreePath)>>, BrokerOpError> {
        let deadline = CleanupStatusLimits::new(
            deadline,
            crate::git::MAX_CLEANUP_STATUS_OUTPUT_BYTES,
            crate::git::MAX_CLEANUP_STATUS_PATH_FIELDS,
        )
        .deadline;
        // The session list is read fresh every time (an adoption takes no
        // GC lock); inside the retirement lane only sessions the run has not
        // resolved yet are canonicalized again.
        let sessions = self.store.live_sessions()?;
        let Some(paths) =
            super::super::retire::resolve_live_paths_for_lane(&sessions, Some(deadline))
        else {
            return Ok(None);
        };
        Ok(Some(
            sessions
                .into_iter()
                .map(|session| session.id)
                .zip(paths)
                .collect(),
        ))
    }

    /// Refuse to remove a checkout any other live session works in.
    ///
    /// A closed session's directory can be adopted again (`start --adopt`,
    /// `--replace-stale`), leaving the closed row naming a live checkout.
    /// Its cleanliness and provenance then describe the live session's work,
    /// so no proof about the closed row authorizes removing it -- and no
    /// `--force` does either. Checked immediately before removal, because
    /// adoption takes no GC lock; paths are compared canonically, and a live
    /// checkout nested inside the directory or containing it counts too.
    pub(crate) fn refuse_live_checkout(
        &self,
        session_id: i64,
        worktree: &Path,
    ) -> Result<(), BrokerOpError> {
        self.refuse_live_checkout_with_deadline(session_id, worktree, self.landing_deadline.get())
    }

    /// Refuse a live checkout using the caller's remaining maintenance budget.
    ///
    /// Artifact reclamation calls this while holding its GC and artifact-use
    /// claims, so a live-path observation cannot extend an inline sweep past
    /// its smaller deadline.
    pub(crate) fn refuse_live_checkout_until(
        &self,
        session_id: i64,
        worktree: &Path,
        deadline: std::time::Instant,
    ) -> Result<(), BrokerOpError> {
        self.refuse_live_checkout_with_deadline(session_id, worktree, Some(deadline))
    }
}
