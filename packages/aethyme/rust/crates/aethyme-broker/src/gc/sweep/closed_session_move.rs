//! Handing a closed session's large caches to the paced trash deleter.

use super::*;

/// How long `finish` itself unlinks files. A small cache is gone, with its
/// bytes counted, well within it; the rest of a large one is moved instead.
const CLOSED_SESSION_DIRECT_REMOVAL: Duration = Duration::from_millis(250);

#[cfg(test)]
thread_local! {
    /// Replaces [`CLOSED_SESSION_DIRECT_REMOVAL`] on this thread.
    pub(in super::super) static DIRECT_REMOVAL_FOR_TEST: std::cell::Cell<Option<Duration>> =
        const { std::cell::Cell::new(None) };
}

/// The deadline of one tree removal. `finish` waits for a closed-session
/// pass, so all its directories share one short allowance that starts with
/// the first; every other pass keeps its removal budget.
pub(in super::super) fn direct_removal_deadline(
    scope: ArtifactSweepScope,
    removal_deadline: Instant,
    allowance_ends: &mut Option<Instant>,
) -> Instant {
    if !matches!(scope, ArtifactSweepScope::ClosedSession(_)) {
        return removal_deadline;
    }
    let allowance = CLOSED_SESSION_DIRECT_REMOVAL;
    #[cfg(test)]
    let allowance = DIRECT_REMOVAL_FOR_TEST.get().unwrap_or(allowance);
    let ends = *allowance_ends.get_or_insert_with(|| Instant::now() + allowance);
    removal_deadline.min(ends)
}

impl Broker {
    /// Rename `relative`, a cache of the closed `session`'s kept checkout
    /// whose removal the caller has already proved and begun, into the
    /// checkout pool's trash: one same-volume rename, whatever its size. The
    /// host deleter unlinks it later, paced and outside every broker lock.
    /// False when the checkout is in no broker pool or the rename is refused;
    /// the directory is then still in place.
    pub(in super::super) fn move_closed_session_cache_to_trash(
        &self,
        session: &crate::Session,
        worktree: &Path,
        relative: &str,
    ) -> bool {
        let _span = crate::phase_telemetry::span("artifact_sweep_closed_session_move");
        let Some(pool) = self.trash_pool_for(session, worktree) else {
            return false;
        };
        let moved = crate::checkout_trash::move_directory_to_trash(
            &pool,
            worktree,
            relative,
            session.id,
            &mut |trash_dir, entry, row| {
                self.record_checkout_trash_row_cause(trash_dir, entry, row)
            },
        );
        let Ok(moved) = moved else {
            crate::phase_telemetry::add(
                "artifact_sweep_closed_session_move_refused",
                Duration::ZERO,
            );
            return false;
        };
        crate::warn_unrecorded(
            "confirm a closed session's cache in the trash",
            self.record_checkout_trash_row(&moved.trash_dir, &moved.entry, moved.row),
        );
        true
    }
}
