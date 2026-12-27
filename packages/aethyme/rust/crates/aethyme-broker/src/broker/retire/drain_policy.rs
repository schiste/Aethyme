//! Which drain a run does and whether free space is short.

use super::*;

impl Broker {
    /// The retirement run's drain: skipped (and counted) while a catch-up
    /// lane is live on this host, which drains this trash anyway and would
    /// only make the run wait for the deleter lock; otherwise the ordinary
    /// drain, waiting for that lock at most `DELETER_LOCK_WAIT`.
    pub(super) fn retirement_trash_drain(
        &self,
        host_dir: Option<&Path>,
        deadline: Instant,
    ) -> crate::checkout_trash::TrashDrainReport {
        // Only this repository's own lane stands in for its drain: another
        // repository's lane does not touch this trash, so the drain takes
        // its turns on the deleter lock as before.
        if host_dir.is_some_and(|dir| {
            self.checkout_trash_catchup_lane_state(dir) == CatchupLaneState::ThisRepository
        }) {
            crate::phase_telemetry::add(
                "checkout_trash_retirement_drain_skipped",
                std::time::Duration::ZERO,
            );
            let rows = self.checkout_trash_rows();
            return crate::checkout_trash::TrashDrainReport {
                entries_pending: rows.values().map(std::collections::BTreeMap::len).sum(),
                oldest_pending_created_ms: crate::checkout_trash::TrashBacklog::of(&rows)
                    .oldest_created_ms,
                skipped_for_catchup_lane: true,
                ..crate::checkout_trash::TrashDrainReport::default()
            };
        }
        let lock_path = host_dir.map(|dir| dir.join(crate::checkout_trash::DELETER_LOCK_FILE));
        self.drain_checkout_trash_with(
            lock_path.as_deref(),
            deadline,
            DrainOptions {
                lock_wait: DELETER_LOCK_WAIT,
                ..DrainOptions::default()
            },
        )
    }

    /// Whether the volume holding `trash` is below the artifact-sweep
    /// headroom (bytes or inodes): the deleter then runs unpaced.
    pub(super) fn checkout_trash_below_headroom(&self, trash: &Path) -> bool {
        let required = crate::load_retention_policy(self.main_root())
            .map(|policy| policy.artifact_sweep_headroom_bytes)
            .unwrap_or(0)
            .max(crate::disk_headroom::DEFAULT_GATE_HEADROOM_BYTES);
        let headroom =
            crate::disk_headroom::available_headroom_at_or_above_for(self.main_root(), trash);
        crate::disk_headroom::sweep_urgency_with_inodes(
            headroom.map(|value| value.bytes),
            required,
            headroom.and_then(|value| value.inodes),
            crate::disk_headroom::MIN_GATE_HEADROOM_INODES,
        ) == crate::disk_headroom::SweepUrgency::Pressured
    }
}
