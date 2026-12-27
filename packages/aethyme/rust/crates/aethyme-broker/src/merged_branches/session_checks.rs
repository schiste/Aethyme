//! What the broker records say must be kept.

use super::*;

impl crate::Broker {
    /// Whether `wanted` accepts the owner of a finished recovery archive in
    /// either archive directory (the pool-side one and the host state one),
    /// stopping at the first it does. `None` when a directory cannot be
    /// resolved, or one that exists or one of its entries cannot be read.
    pub(super) fn any_archive_owner(&self, mut wanted: impl FnMut(&str) -> bool) -> Option<bool> {
        let roots = {
            let _span = crate::phase_telemetry::span("merged_branches_archive_roots");
            self.checked_recovery_archive_roots()
        };
        let Some(roots) = roots else {
            crate::phase_telemetry::add("merged_branches_archive_roots_unknown", Duration::ZERO);
            return None;
        };
        for root in roots {
            let Some(listing) = root.read().ok()? else {
                continue;
            };
            for entry in listing {
                let name = entry.ok()?.file_name();
                crate::phase_telemetry::add("merged_branches_archive_entries", Duration::ZERO);
                if archive_owner(&name.to_string_lossy()).is_some_and(&mut wanted) {
                    return Some(true);
                }
            }
        }
        Some(false)
    }

    /// Whether `session` still has state a person could restore, so its
    /// branch must stay: anything not plainly cleaned (open or closed), or a
    /// cleaned session with a finished recovery archive. `None` when that
    /// cannot be told, which also keeps the branch.
    ///
    /// The one place that decides it. Any feature that keeps restorable state
    /// for a session elsewhere (an archive that can bring an idle session back
    /// at its path, say) extends this function, and the branch lane then keeps
    /// such sessions' branches without further change.
    ///
    /// Reads the archive directories now.
    pub(crate) fn has_restorable_state(&self, session: &crate::Session) -> Option<bool> {
        self.has_restorable_state_with(session, |owner| {
            let _span = crate::phase_telemetry::span("merged_branches_archive_listing_fresh");
            self.any_archive_owner(|found| found == owner)
        })
    }

    /// The rule itself, for every caller of [`Self::has_restorable_state`]
    /// and for the judging loop, which differ only in where the archive names
    /// come from: `archived` says whether a finished recovery archive belongs
    /// to a session id, `None` when that cannot be told, and is asked only
    /// when nothing cheaper decides.
    pub(super) fn has_restorable_state_with(
        &self,
        session: &crate::Session,
        archived: impl FnOnce(&str) -> Option<bool>,
    ) -> Option<bool> {
        if session.cleanup_state != crate::SessionCleanupState::Cleaned {
            return Some(true);
        }
        // Retired through an archive that `start --reuse` restores at the
        // same path: recorded with the session, and marked by a tombstone.
        let recorded = {
            let _span = crate::phase_telemetry::span("merged_branches_archive_record");
            self.session_archive_recorded(session.id)?
        };
        if recorded {
            return Some(true);
        }
        let tombstone = {
            let _span = crate::phase_telemetry::span("merged_branches_tombstone");
            crate::broker::is_checkout_tombstone(Path::new(&session.worktree_path))
        };
        if tombstone {
            return Some(true);
        }
        // A retired checkout restores from its branch for as long as its
        // tombstone may stand (`recovery_archive_days`), whether or not the
        // tombstone is still there: removing one early (past the artifact
        // max age) must not shorten the branch's retention.
        if session.origin == crate::SessionOrigin::Spawned
            && let Some(completed) = session.cleanup_completed_at
        {
            let days = crate::load_retention_policy(self.main_root())
                .map(|policy| policy.recovery_archive_days)
                .unwrap_or(90);
            let age_ms = crate::clock::epoch_ms().saturating_sub(completed);
            if days == 0 || age_ms < i64::from(days).saturating_mul(86_400_000) {
                return Some(true);
            }
        }
        archived(&session.id.to_string())
    }

    /// Why the branch must stay, judged afresh: every session that uses it
    /// now, and whether a checkout has it checked out now. `None` when it may
    /// go.
    pub(super) fn keep_reason_now(&self, name: &str) -> Option<&'static str> {
        let Ok(sessions) = self.store_ref().sessions_on_branch(name) else {
            return Some("unknown");
        };
        if sessions.is_empty() {
            return Some("unknown");
        }
        if sessions
            .iter()
            .any(|session| session.cleanup_state != crate::SessionCleanupState::Cleaned)
        {
            return Some("session_not_cleaned");
        }
        // A start or restore registering a checkout for one of these
        // sessions holds a start reservation and adds its worktree outside
        // the lifecycle claim; its branch must survive the add.
        if sessions.iter().any(|session| {
            crate::start_reservation::path_is_reserved(
                self.main_root(),
                Path::new(&session.worktree_path),
            )
        }) {
            return Some("start_reserved");
        }
        for session in &sessions {
            match self.has_restorable_state(session) {
                Some(false) => {}
                Some(true) => return Some("recovery_archive"),
                None => return Some("unknown"),
            }
        }
        match branch_checked_out_now(self.repo_handle(), name) {
            Some(false) => None,
            Some(true) => Some("checked_out"),
            None => Some("unknown"),
        }
    }
}
