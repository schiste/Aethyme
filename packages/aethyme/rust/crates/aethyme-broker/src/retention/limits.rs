//! Policy constants and protected directory names.

use super::*;

pub const BROKER_CONFIG_RELPATH: &str = ".aethyme/broker.toml";

pub const RETENTION_POLICY_SCHEMA_VERSION: u32 = 1;

pub(crate) const MIN_RECOVERY_ARCHIVE_RETENTION_MS: u64 = 15 * 24 * 60 * 60 * 1_000;

pub(super) const RETENTION_POLICY_FIELDS: &[&str] = &[
    "schema_version",
    "terminal_events_days",
    "gate_results_days",
    "terminal_merge_queue_days",
    "command_metrics_days",
    "closed_worktrees_days",
    "closed_worktree_grace_hours",
    "auto_cleanup_worktrees_on_finish",
    "compact_closed_worktrees",
    "publication_exposure_days",
    "retained_bytes_budget",
    "artifact_reclaim_days",
    "orphan_worktree_roots_days",
    "session_abandoned_after_hours",
    "session_landed_after_hours",
    "session_merged_after_hours",
    "session_no_work_abandoned_after_hours",
    "expire_abandoned_task_leases",
    "idle_session_artifact_hours",
    "artifact_sweep_budget_ms",
    "artifact_sweep_headroom_bytes",
    "artifact_sweep_interval_hours",
    "artefact_directories",
    "startup_budget_ms",
    "routine_size_budget_ms",
    "size_record_ttl_hours",
    "recovery_archive_days",
    "gate_cache_bytes_budget",
];

/// Directory names that are repository source or control roots rather than
/// regenerable build output. Configured artefact names use a deliberately
/// broad non-empty-directory witness, so allowing these names would let a
/// typo turn normal repository content into a deletion candidate.
///
/// Two groups, and the second carries the larger loss. Source and tooling roots
/// (`src`, `lib`, `tests`, `docs`) are tracked, so removing one costs a
/// checkout. Data roots (`data`, `fixtures`, `logs`, `coverage`) are usually
/// ignored, and being ignored is exactly what makes them grow large enough to
/// tempt an operator into listing them -- and unrecoverable once removed. That
/// is the case the built-in catalog's fixed list was written to refuse:
/// "large and ignored" also matches a downloaded dataset or a local database
/// someone cannot rebuild.
pub(super) const PROTECTED_ARTEFACT_DIRECTORY_NAMES: &[&str] = &[
    ".aethyme", ".git", ".github", ".gitlab", ".idea", ".vscode", "coverage", "data", "doc",
    "docs", "example", "examples", "fixtures", "include", "lib", "logs", "src", "test", "tests",
];

pub(crate) fn is_safe_artefact_directory_name(name: &str) -> bool {
    !PROTECTED_ARTEFACT_DIRECTORY_NAMES
        .iter()
        .any(|protected| name.eq_ignore_ascii_case(protected))
}
