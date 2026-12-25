//! The default retention policy.

use super::*;

impl Default for RetentionPolicy {
    fn default() -> Self {
        Self {
            schema_version: RETENTION_POLICY_SCHEMA_VERSION,
            terminal_events_days: 180,
            gate_results_days: 30,
            terminal_merge_queue_days: 180,
            command_metrics_days: 30,
            closed_worktrees_days: 7,
            closed_worktree_grace_hours: 24,
            auto_cleanup_worktrees_on_finish: true,
            compact_closed_worktrees: false,
            publication_exposure_days: 30,
            retained_bytes_budget: 1_073_741_824,
            artifact_reclaim_days: 0,
            orphan_worktree_roots_days: 1,
            session_abandoned_after_hours: 24,
            session_landed_after_hours: 4,
            session_merged_after_hours: 2,
            session_no_work_abandoned_after_hours: 4,
            expire_abandoned_task_leases: false,
            idle_session_artifact_hours: 24,
            artifact_sweep_budget_ms: 5_000,
            artifact_sweep_headroom_bytes: 16 * 1024 * 1024 * 1024,
            artifact_sweep_interval_hours: 24,
            artefact_directories: Vec::new(),
            startup_budget_ms: 25,
            routine_size_budget_ms: 200,
            size_record_ttl_hours: 24,
            recovery_archive_days: 90,
            // Half the free space a gate demands before it starts. One warm
            // cargo target for this workspace is 2-8 GiB, so the budget keeps
            // a typical cache warm while an overgrown one -- the 7.7 GiB entry
            // behind #295 -- is proposed rather than silently retained.
            gate_cache_bytes_budget: crate::DEFAULT_GATE_HEADROOM_BYTES / 2,
        }
    }
}
