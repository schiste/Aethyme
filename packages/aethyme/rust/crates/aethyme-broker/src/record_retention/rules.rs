//! What expires, after how long, and what is kept whatever its age.
//!
//! In each condition `r` is the row and `?1` the cutoff (epoch ms).

pub(super) const DAY_MS: i64 = 86_400_000;

pub(super) struct Rule {
    /// Names the rule in telemetry and in the stored position.
    pub(super) name: &'static str,
    pub(super) table: &'static str,
    pub(super) keep_days: u32,
    /// The column that grows with the row id: the walk stops at the first
    /// row younger than the cutoff. `None` walks the whole table.
    pub(super) time_column: Option<&'static str>,
    /// Days until a finished walk starts over.
    pub(super) again_after_days: i64,
    pub(super) expired: &'static str,
}

/// The row's session is not open (or the row has none).
macro_rules! session_not_open {
    ($($session:tt)+) => {
        concat!(
            "NOT EXISTS (SELECT 1 FROM sessions s WHERE s.id = ",
            $($session)+,
            " AND s.cleanup_state = 'open')"
        )
    };
}

/// A finished operation no reader needs any more. Kept: the newest row of
/// each repository (its id is the repository's operation generation), filed
/// reports (their scope prevents a second filing), published trains (their
/// reason is the proof), and rows a review lifecycle refers to.
macro_rules! finished_operation {
    ($effect:literal) => {
        concat!(
            "r.effect ",
            $effect,
            " AND r.status IN ('succeeded', 'failed', 'reconciled_succeeded',
                               'reconciled_failed')
             AND COALESCE(r.finished_at, r.updated_at) < ?1
             AND r.scope NOT LIKE 'report:%'
             AND COALESCE(r.authorization_reason, '')
                 NOT LIKE 'publish verified integration train %'
             AND r.id < (SELECT MAX(n.id) FROM coordinated_operations n
                         WHERE n.repository = r.repository)
             AND r.id NOT IN (SELECT unlock_operation_id FROM review_lifecycles
                              WHERE unlock_operation_id IS NOT NULL)
             AND r.id NOT IN (SELECT operation_id FROM review_lifecycle_transitions
                              WHERE operation_id IS NOT NULL)
             AND ",
            session_not_open!("r.session_id")
        )
    };
}

/// A per-session cache entry in broker meta whose session is not open.
macro_rules! session_cache {
    ($prefix:literal, $length:literal) => {
        concat!(
            "(r.key GLOB '",
            $prefix,
            "[0-9]*' AND substr(r.key, ",
            $length,
            ") NOT GLOB '*[^0-9]*' AND ",
            session_not_open!(concat!("CAST(substr(r.key, ", $length, ") AS INTEGER)")),
            ")"
        )
    };
}

pub(super) const RULES: &[Rule] = &[
    Rule {
        name: "observation_events",
        table: "events",
        keep_days: 14,
        time_column: Some("ts"),
        again_after_days: 7,
        expired: concat!(
            "r.ts < ?1 AND ",
            session_not_open!("r.session_id"),
            " AND (
                r.kind IN ('lease.released', 'lease.overlap',
                           'broker.command.succeeded', 'pr_watch.polled')
                OR (r.kind = 'broker.gc.artifacts-swept'
                    AND r.id < (SELECT MAX(n.id) FROM events n WHERE n.kind = r.kind))
                OR (r.kind IN ('operation.prepared', 'operation.running',
                               'operation.succeeded', 'operation.failed')
                    AND r.session_id NOT IN (
                        SELECT session_id FROM coordinated_operations
                        WHERE status IN ('prepared', 'running', 'outcome_unknown')))
                OR (r.kind IN ('session.holder_bound', 'graph.integrity_checked')
                    AND EXISTS (SELECT 1 FROM events n
                                WHERE n.session_id = r.session_id
                                  AND n.kind = r.kind AND n.id > r.id)))"
        ),
    },
    Rule {
        name: "failed_command_events",
        table: "events",
        keep_days: 30,
        time_column: Some("ts"),
        again_after_days: 7,
        expired: concat!(
            "r.ts < ?1 AND r.kind = 'broker.command.failed' AND ",
            session_not_open!("r.session_id")
        ),
    },
    Rule {
        name: "read_operations",
        table: "coordinated_operations",
        keep_days: 14,
        time_column: Some("created_at"),
        again_after_days: 7,
        expired: finished_operation!("= 'read'"),
    },
    Rule {
        name: "write_operations",
        table: "coordinated_operations",
        keep_days: 30,
        time_column: Some("created_at"),
        again_after_days: 7,
        expired: finished_operation!("<> 'read'"),
    },
    Rule {
        name: "guarded_executions",
        table: "guarded_exec_receipts",
        keep_days: 14,
        time_column: Some("created_at_ms"),
        again_after_days: 7,
        // `unknown` may still get its late outcome.
        expired: concat!(
            "r.updated_at_ms < ?1 AND r.phase IN ('completed', 'not_started')
             AND r.command_outcome <> 'unknown' AND ",
            session_not_open!("r.session_id")
        ),
    },
    Rule {
        name: "session_caches",
        table: "meta",
        keep_days: 1,
        time_column: None,
        again_after_days: 1,
        expired: concat!(
            "(",
            session_cache!("pr_overlap.checked.", "20"),
            " OR ",
            session_cache!("main_drift.", "12"),
            ")"
        ),
    },
];
