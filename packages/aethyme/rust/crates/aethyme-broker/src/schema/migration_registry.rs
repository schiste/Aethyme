//! The ordered migration list and the lists that classify it.

use super::*;

pub(super) const MIGRATIONS: &[&str] = &[
    MIGRATION_V1,
    MIGRATION_V2,
    MIGRATION_V3,
    MIGRATION_V4,
    MIGRATION_V5,
    MIGRATION_V6,
    MIGRATION_V7,
    MIGRATION_V8,
    MIGRATION_V9,
    MIGRATION_V10,
    MIGRATION_V11,
    MIGRATION_V12,
    MIGRATION_V13,
    MIGRATION_V14,
    MIGRATION_V15,
    MIGRATION_V16,
    MIGRATION_V17,
    MIGRATION_V18,
    MIGRATION_V19,
    MIGRATION_V20,
    MIGRATION_V21,
    MIGRATION_V22,
    MIGRATION_V23,
    MIGRATION_V24,
    MIGRATION_V25,
    MIGRATION_V26,
    MIGRATION_V27,
    MIGRATION_V28,
    MIGRATION_V29,
    MIGRATION_V30,
    MIGRATION_V31,
    MIGRATION_V32,
    MIGRATION_V33,
    MIGRATION_V34,
    MIGRATION_V35,
    MIGRATION_V36,
    MIGRATION_V37,
    MIGRATION_V38,
    MIGRATION_V39,
    MIGRATION_V40,
    MIGRATION_V41,
    MIGRATION_V42,
    MIGRATION_V43,
    MIGRATION_V44,
    MIGRATION_V45,
    MIGRATION_V46,
    MIGRATION_V47,
    MIGRATION_V48,
    MIGRATION_V49,
    MIGRATION_V50,
    MIGRATION_V51,
    MIGRATION_V52,
    MIGRATION_V53,
    MIGRATION_V54,
    MIGRATION_V55,
    MIGRATION_V56,
    MIGRATION_V57,
    MIGRATION_V58,
    MIGRATION_V59,
    MIGRATION_V60,
    MIGRATION_V61,
    MIGRATION_V62,
    MIGRATION_V63,
    MIGRATION_V64,
    MIGRATION_V65,
    MIGRATION_V66,
    MIGRATION_V67,
    MIGRATION_V68,
];

/// Migrations that only add columns. One is skipped when every column it adds
/// already exists, which a build from an unmerged branch may have done under
/// the same version number (see the module docs).
pub(super) const COLUMN_ONLY_MIGRATIONS: &[(i64, &[(&str, &str)])] = &[
    (49, &[("coordinated_operations", "agent_provenance_json")]),
    (52, &[("gate_results", "execution_profile_hash")]),
    (63, &[("guarded_exec_receipts", "boot_id")]),
    (64, &[("coordinated_operations", "run_nonce")]),
    (
        67,
        &[
            ("sessions", "trace_id"),
            ("sessions", "jj_change_id"),
            ("sessions", "rebase_count"),
            ("sessions", "conflict_count"),
            ("sessions", "train_id"),
        ],
    ),
];

/// Migrations whose tables the repair pass re-creates, with `IF NOT EXISTS`,
/// when a database records the version but lacks one of the tables.
pub(super) const TABLE_MIGRATIONS: &[(i64, &str, &[&str])] = &[
    (
        48,
        MIGRATION_V48,
        &[
            "repository_watches",
            "repository_watch_pull_requests",
            "repository_watch_events",
            "repository_delivery_subscriptions",
            "repository_delivery_outbox",
        ],
    ),
    (50, MIGRATION_V50, &["verification_candidates"]),
    (53, MIGRATION_V53, &["spawned_worktree_instances"]),
    (55, MIGRATION_V55, &["guarded_exec_receipts"]),
    (56, MIGRATION_V56, &["base_failure_incidents"]),
    (57, MIGRATION_V57, &["guarded_exec_helper_observations"]),
    (
        59,
        MIGRATION_V59,
        &[
            "session_cleanup_revision",
            "cleanup_cohort_dirty_sessions",
            "cleanup_cohort_scans",
            "cleanup_cohort_scan_rows",
            "cleanup_cohort_scan_path_ancestors",
            "cleanup_cohort_scan_groups",
            "closed_checkout_cleanup_requests",
        ],
    ),
    (61, MIGRATION_V61, &["automation_notes"]),
    (
        66,
        MIGRATION_V66,
        &["session_stacks", "remote_branch_cleanup"],
    ),
    (
        68,
        MIGRATION_V68,
        &["broker_events", "broker_event_sink_outbox"],
    ),
];

pub(super) const TRIGGER_MIGRATIONS: &[(i64, &str, &[&str])] = &[
    (
        68,
        MIGRATION_V68,
        &[
            "broker_events_sink_outbox_insert",
            "broker_events_immutable_update",
            "broker_events_immutable_delete",
            "sessions_trace_id_insert",
        ],
    ),
    (
        59,
        MIGRATION_V59,
        &[
            "session_cleanup_revision_insert",
            "session_cleanup_revision_delete",
            "session_cleanup_revision_update",
            "session_cleanup_revision_witness_insert",
            "session_cleanup_revision_witness_update",
            "session_cleanup_revision_witness_delete",
        ],
    ),
];

pub(super) const INDEX_REPAIRS: &[(i64, &str, &[&str])] = &[
    (
        59,
        "CREATE INDEX IF NOT EXISTS cleanup_cohort_scan_rows_unresolved
     ON cleanup_cohort_scan_rows(namespace)
     WHERE resolution_error IS NOT NULL;",
        &["cleanup_cohort_scan_rows_unresolved"],
    ),
    (65, MIGRATION_V65, &["sessions_by_worktree_path"]),
];

// v59 was published before alias refresh checkpoints gained their own
// generation and progress sequence. CREATE TABLE IF NOT EXISTS cannot add
// these columns to an already-v59 database, so repair the additive fields
// without changing the schema protocol floor.
pub(super) const COLUMN_REPAIRS: &[(i64, &str, &str, &str)] = &[
    (67, "sessions", "trace_id", "TEXT"),
    (67, "sessions", "jj_change_id", "TEXT"),
    (67, "sessions", "rebase_count", "INTEGER NOT NULL DEFAULT 0"),
    (
        67,
        "sessions",
        "conflict_count",
        "INTEGER NOT NULL DEFAULT 0",
    ),
    (67, "sessions", "train_id", "TEXT"),
    (
        59,
        "cleanup_cohort_scans",
        "alias_refresh_generation",
        "INTEGER NOT NULL DEFAULT 0",
    ),
    (
        59,
        "cleanup_cohort_scans",
        "progress_sequence",
        "INTEGER NOT NULL DEFAULT 0",
    ),
];
