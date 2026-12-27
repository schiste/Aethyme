//! Bounded coordination-lock measurements.
//!
//! The coordinator deliberately keeps the lock policy unchanged here. This
//! surface answers the question that must precede a finer-grained policy:
//! how long writes hold a lock, how long callers wait, and whether the waits
//! can be shown to be for disjoint known scopes. Samples are read from the
//! additive `coordination_timing` object in operation details, so older rows
//! remain valid but are reported as unmeasured rather than guessed at.

use crate::store::BrokerStore;
use crate::types::{
    CoordinatedOperation, OperationEffect, OperationHistoryQuery, OperationProvider,
};
use serde::Serialize;
use std::collections::BTreeMap;

mod collect;
mod contention;
mod distributions;
mod samples;
mod scope_names;

pub(crate) use collect::from_store;
#[cfg(test)]
use contention::disjoint_known_scopes;
use contention::queue_depth_distribution;
use contention::unrelated_contention;
use distributions::distribution;
use distributions::operation_kind;
use distributions::queue_depths;
use samples::operation_timing;
use scope_names::known_scope;
use scope_names::session_branch_scope;

pub const OPERATION_STATS_SCHEMA_VERSION: u32 = 1;

pub const DEFAULT_OPERATION_STATS_LIMIT: u32 = 500;

pub const MAX_OPERATION_STATS_LIMIT: u32 = 500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct OperationTimingDistribution {
    pub sample_count: usize,
    pub total_ms: i64,
    pub p50_ms: Option<i64>,
    pub p99_ms: Option<i64>,
    pub max_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct OperationQueueDepthStats {
    pub sample_count: usize,
    pub p50: Option<usize>,
    pub p99: Option<usize>,
    pub max: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OperationKindStats {
    pub kind: String,
    pub sample_count: usize,
    pub lock_hold_ms: OperationTimingDistribution,
    pub queue_wait_ms: OperationTimingDistribution,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct HooksOutsideLockStats {
    pub sample_count: usize,
    pub lock_hold_ms: OperationTimingDistribution,
    pub queue_wait_ms: OperationTimingDistribution,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct UnrelatedContentionStats {
    /// Completed waits for which both sides named disjoint, known scopes.
    /// Unknown or repository-wide scopes are intentionally excluded.
    pub sample_count: usize,
    pub total_queue_wait_ms: i64,
    pub max_queue_wait_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct NarrowLaneStats {
    /// Completed writes whose final lock key was a resource lane
    /// (`<repository>::<resource>`) rather than the repository-wide key.
    pub sample_count: usize,
    /// Of those, commits and pushes that held only their session branch lane.
    pub session_branch_sample_count: usize,
    pub lock_hold_ms: OperationTimingDistribution,
    pub queue_wait_ms: OperationTimingDistribution,
    /// Git pushes, commits and fetches whose journal row records a lane
    /// decision (`coordination_timing.narrow_lane`), refused ones included.
    pub taken_count: usize,
    pub unavailable_count: usize,
    /// Unavailable decisions by stable reason code.
    pub unavailable_by_reason: BTreeMap<String, usize>,
    /// The same decisions per kind (`push`, `commit`, `fetch`).
    pub by_kind: BTreeMap<String, NarrowLaneDecisionCounts>,
}

#[derive(Debug, Clone, Serialize, Default, PartialEq, Eq)]
pub struct NarrowLaneDecisionCounts {
    pub taken_count: usize,
    pub unavailable_count: usize,
    pub unavailable_by_reason: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct RefDeterminationStats {
    pub pr_merge_operation_count: usize,
    pub measured_count: usize,
    pub succeeded_count: usize,
    pub failed_count: usize,
    pub duration_ms: OperationTimingDistribution,
    pub unmeasured_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct OperationStats {
    pub schema_version: u32,
    pub repository: Option<String>,
    pub history_limit: u32,
    pub history_truncated: bool,
    pub observed_operations: usize,
    pub measured_operations: usize,
    pub unmeasured_operations: usize,
    pub lock_hold_ms: OperationTimingDistribution,
    pub queue_wait_ms: OperationTimingDistribution,
    pub queue_depth: OperationQueueDepthStats,
    pub by_kind: Vec<OperationKindStats>,
    pub hooks_outside_lock: HooksOutsideLockStats,
    pub unrelated_contention: UnrelatedContentionStats,
    pub narrow_lanes: NarrowLaneStats,
    pub pr_merge_ref_determination: RefDeterminationStats,
    pub interpretation: String,
}

#[derive(Debug, Clone)]
struct Timing {
    lock_key: String,
    wait_started_at: Option<i64>,
    acquired_at: Option<i64>,
    released_at: Option<i64>,
    queue_wait_ms: Option<i64>,
    lock_hold_ms: Option<i64>,
    hooks_outside_lock: bool,
    ref_determination_ms: Option<i64>,
    ref_determination_succeeded: Option<bool>,
    /// `(kind, unavailable reason)`; `None` reason when the lane was taken.
    narrow_lane: Option<(String, Option<String>)>,
}

#[derive(Debug, Clone)]
struct Sample {
    operation_id: i64,
    kind: String,
    lock_key: String,
    wait_started_at: i64,
    acquired_at: i64,
    released_at: i64,
    queue_wait_ms: i64,
    lock_hold_ms: i64,
    hooks_outside_lock: bool,
    session_branch_lane: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_use_nearest_rank_and_keep_empty_stats_explicit() {
        let result = distribution(vec![30, 10, 20, 40]);
        assert_eq!(result.sample_count, 4);
        assert_eq!(result.total_ms, 100);
        assert_eq!(result.p50_ms, Some(20));
        assert_eq!(result.p99_ms, Some(40));
        assert_eq!(
            distribution(Vec::new()),
            OperationTimingDistribution::default()
        );
    }

    #[test]
    fn disjoint_scope_detection_is_conservative_for_repository_scope() {
        let operation = |id: i64, scope: &str| CoordinatedOperation {
            id,
            session_id: 1,
            provider: OperationProvider::Git,
            repository: "github.com/o/r".into(),
            scope: scope.into(),
            effect: OperationEffect::Write,
            status: crate::OperationStatus::Succeeded,
            authorization_reason: None,
            command_json: "[\"git\",\"push\"]".into(),
            pid: 1,
            exit_code: Some(0),
            details_json: None,
            created_at: 1,
            updated_at: 2,
            finished_at: Some(2),
            host_operation_id: None,
            identity_provenance: crate::OperationIdentityProvenance::VerifiedCanonical,
            agent_provenance: None,
        };
        assert!(disjoint_known_scopes(
            &operation(1, "ref:one"),
            &operation(2, "ref:two")
        ));
        assert!(!disjoint_known_scopes(
            &operation(1, "repository"),
            &operation(2, "ref:two")
        ));
        // Session pushes of different branches that queued on one key are
        // unrelated contention; a commit and a push of one branch are not.
        assert!(disjoint_known_scopes(
            &operation(1, "session-push:refs/heads/agent/a"),
            &operation(2, "session-push:refs/heads/agent/b")
        ));
        assert!(!disjoint_known_scopes(
            &operation(1, "session-commit:refs/heads/agent/a"),
            &operation(2, "session-push:refs/heads/agent/a")
        ));
        assert!(!disjoint_known_scopes(
            &operation(1, "session-push:pr-create:agent/a"),
            &operation(2, "session-push:refs/heads/agent/b")
        ));
    }

    #[test]
    fn stats_group_completed_timings_and_count_only_known_unrelated_waits() {
        let temporary = tempfile::tempdir().unwrap();
        let database = temporary.path().join("broker.db");
        drop(BrokerStore::open(&database).unwrap());
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection
            .execute(
                "INSERT INTO sessions (
                     id, worktree_path, branch, origin, status,
                     created_at, updated_at, last_activity_at
                 ) VALUES (1, '/repo', 'agent/one', 'adopted', 'active', 1, 1, 1)",
                [],
            )
            .unwrap();
        drop(connection);
        let mut store = BrokerStore::open(&database).unwrap();

        let record =
            |store: &mut BrokerStore, command: &str, scope: &str, timing: serde_json::Value| {
                let operation = store
                    .create_coordinated_operation(&crate::NewCoordinatedOperation {
                        session_id: 1,
                        provider: if command.starts_with("[\"gh\"") {
                            OperationProvider::Github
                        } else {
                            OperationProvider::Git
                        },
                        repository: "github.com/o/r".into(),
                        scope: scope.into(),
                        effect: OperationEffect::Write,
                        authorization_reason: Some("test".into()),
                        command_json: command.into(),
                        pid: 1,
                        host_operation_id: None,
                        identity_provenance: crate::OperationIdentityProvenance::VerifiedCanonical,
                    })
                    .unwrap();
                let details = serde_json::json!({ "coordination_timing": timing }).to_string();
                store
                    .transition_coordinated_operation(
                        operation.id,
                        crate::OperationStatus::Succeeded,
                        Some(0),
                        Some(&details),
                    )
                    .unwrap();
            };

        let timing = |lock_key, wait_started, acquired, released, queue_wait, hold, hooks| {
            serde_json::json!({
                "lock_key": lock_key,
                "lock_wait_started_at": wait_started,
                "lock_acquired_at": acquired,
                "lock_released_at": released,
                "queue_wait_ms": queue_wait,
                "lock_hold_ms": hold,
                "hooks_outside_lock": hooks,
            })
        };
        record(
            &mut store,
            "[\"git\",\"push\"]",
            "ref:one",
            timing("github.com/o/r", 100, 100, 500, 0, 400, false),
        );
        record(
            &mut store,
            "[\"git\",\"push\"]",
            "ref:two",
            timing("github.com/o/r", 200, 600, 700, 400, 100, true),
        );
        let mut merge_timing = timing("github.com/o/r", 800, 800, 900, 0, 100, false);
        merge_timing["ref_determination_ms"] = serde_json::json!(12);
        merge_timing["ref_determination_succeeded"] = serde_json::json!(true);
        record(
            &mut store,
            "[\"gh\",\"pr\",\"merge\",\"7\"]",
            "repository",
            merge_timing,
        );

        let report = from_store(&store, None, 50).unwrap();
        assert_eq!(report.observed_operations, 3);
        assert_eq!(report.measured_operations, 3);
        assert_eq!(report.lock_hold_ms.p50_ms, Some(100));
        assert_eq!(report.lock_hold_ms.p99_ms, Some(400));
        assert_eq!(report.queue_wait_ms.p99_ms, Some(400));
        assert_eq!(report.queue_depth.sample_count, 1);
        assert_eq!(report.queue_depth.max, Some(1));
        assert_eq!(report.unrelated_contention.sample_count, 1);
        assert_eq!(report.unrelated_contention.total_queue_wait_ms, 400);
        assert_eq!(report.hooks_outside_lock.sample_count, 1);
        assert_eq!(report.pr_merge_ref_determination.measured_count, 1);
        assert_eq!(
            report.pr_merge_ref_determination.duration_ms.p50_ms,
            Some(12)
        );
        assert_eq!(report.by_kind.len(), 2);
        assert_eq!(report.narrow_lanes.sample_count, 0);
    }

    #[test]
    fn stats_count_resource_lanes_and_session_branch_lanes() {
        let temporary = tempfile::tempdir().unwrap();
        let database = temporary.path().join("broker.db");
        drop(BrokerStore::open(&database).unwrap());
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection
            .execute(
                "INSERT INTO sessions (
                     id, worktree_path, branch, origin, status,
                     created_at, updated_at, last_activity_at
                 ) VALUES (1, '/repo', 'agent/one', 'adopted', 'active', 1, 1, 1)",
                [],
            )
            .unwrap();
        drop(connection);
        let mut store = BrokerStore::open(&database).unwrap();
        for (provider, command, scope, lock_key) in [
            (
                OperationProvider::Git,
                "[\"git\",\"commit\",\"-m\",\"x\"]",
                "session-commit:refs/heads/agent/one",
                "github.com/o/r::git-ref/refs/heads/agent/one",
            ),
            (
                OperationProvider::Git,
                "[\"git\",\"push\"]",
                "session-push:refs/heads/agent/one",
                "github.com/o/r::git-ref/refs/heads/agent/one",
            ),
            (
                OperationProvider::Github,
                "[\"gh\",\"pr\",\"edit\",\"7\"]",
                "pull/7",
                "github.com/o/r::pull/7",
            ),
            (
                OperationProvider::Git,
                "[\"git\",\"push\"]",
                "session-push:refs/heads/agent/one",
                "github.com/o/r",
            ),
        ] {
            let operation = store
                .create_coordinated_operation(&crate::NewCoordinatedOperation {
                    session_id: 1,
                    provider,
                    repository: "github.com/o/r".into(),
                    scope: scope.into(),
                    effect: OperationEffect::Write,
                    authorization_reason: Some("test".into()),
                    command_json: command.into(),
                    pid: 1,
                    host_operation_id: None,
                    identity_provenance: crate::OperationIdentityProvenance::VerifiedCanonical,
                })
                .unwrap();
            let details = serde_json::json!({ "coordination_timing": {
                "lock_key": lock_key,
                "lock_wait_started_at": 10,
                "lock_acquired_at": 10,
                "lock_released_at": 20,
                "queue_wait_ms": 0,
                "lock_hold_ms": 10,
            }})
            .to_string();
            store
                .transition_coordinated_operation(
                    operation.id,
                    crate::OperationStatus::Succeeded,
                    Some(0),
                    Some(&details),
                )
                .unwrap();
        }
        let report = from_store(&store, None, 50).unwrap();
        assert_eq!(report.measured_operations, 4);
        assert_eq!(report.narrow_lanes.sample_count, 3);
        assert_eq!(report.narrow_lanes.session_branch_sample_count, 2);
        assert_eq!(report.narrow_lanes.lock_hold_ms.sample_count, 3);
    }

    #[test]
    fn stats_aggregate_lane_decisions_by_reason_including_refused_writes() {
        let temporary = tempfile::tempdir().unwrap();
        let database = temporary.path().join("broker.db");
        drop(BrokerStore::open(&database).unwrap());
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection
            .execute(
                "INSERT INTO sessions (
                     id, worktree_path, branch, origin, status,
                     created_at, updated_at, last_activity_at
                 ) VALUES (1, '/repo', 'agent/one', 'adopted', 'active', 1, 1, 1)",
                [],
            )
            .unwrap();
        drop(connection);
        let mut store = BrokerStore::open(&database).unwrap();
        let completed = |lane: &str, kind: &str, reason: Option<&str>| {
            serde_json::json!({ "coordination_timing": {
                "lock_key": "github.com/o/r",
                "lock_wait_started_at": 10,
                "lock_acquired_at": 10,
                "lock_released_at": 20,
                "queue_wait_ms": 0,
                "lock_hold_ms": 10,
                "narrow_lane": lane,
                "narrow_lane_kind": kind,
                "narrow_lane_unavailable_reason": reason,
            }})
        };
        // A write refused while waiting has no acquired lock but still
        // recorded its decision.
        let refused = serde_json::json!({
            "reason": "local_git_lane_unavailable",
            "coordination_timing": {
                "lock_key": "git-common:1:2",
                "lock_wait_started_at": 10,
                "lock_acquired_at": null,
                "lock_released_at": null,
                "queue_wait_ms": 59_000,
                "narrow_lane": "unavailable",
                "narrow_lane_kind": "push",
                "narrow_lane_unavailable_reason": "repository_extension",
            }
        });
        for (command, details, status) in [
            (
                "[\"git\",\"push\"]",
                completed("unavailable", "push", Some("repository_extension")),
                crate::OperationStatus::Succeeded,
            ),
            (
                "[\"git\",\"push\"]",
                refused,
                crate::OperationStatus::Failed,
            ),
            (
                "[\"git\",\"push\"]",
                completed("taken", "push", None),
                crate::OperationStatus::Succeeded,
            ),
            (
                "[\"git\",\"commit\"]",
                completed("unavailable", "commit", Some("ambient_git_override")),
                crate::OperationStatus::Succeeded,
            ),
        ] {
            let operation = store
                .create_coordinated_operation(&crate::NewCoordinatedOperation {
                    session_id: 1,
                    provider: OperationProvider::Git,
                    repository: "github.com/o/r".into(),
                    scope: "repository".into(),
                    effect: OperationEffect::Write,
                    authorization_reason: Some("test".into()),
                    command_json: command.into(),
                    pid: 1,
                    host_operation_id: None,
                    identity_provenance: crate::OperationIdentityProvenance::VerifiedCanonical,
                })
                .unwrap();
            store
                .transition_coordinated_operation(
                    operation.id,
                    status,
                    None,
                    Some(&details.to_string()),
                )
                .unwrap();
        }
        let report = from_store(&store, None, 50).unwrap();
        let lanes = &report.narrow_lanes;
        assert_eq!(lanes.taken_count, 1);
        assert_eq!(lanes.unavailable_count, 3);
        assert_eq!(
            lanes.unavailable_by_reason.get("repository_extension"),
            Some(&2)
        );
        assert_eq!(
            lanes.unavailable_by_reason.get("ambient_git_override"),
            Some(&1)
        );
        let push = &lanes.by_kind["push"];
        assert_eq!((push.taken_count, push.unavailable_count), (1, 2));
        assert_eq!(lanes.by_kind["commit"].unavailable_count, 1);
        // The refused row is not a timing sample.
        assert_eq!(report.measured_operations, 3);
    }
}
