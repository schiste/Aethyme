//! Bounded, privacy-preserving repository-quality recommendations.
//!
//! Producers consume typed broker history and only project allowlisted facts.
//! They never inspect task text, command output, diffs, file contents,
//! environment values, or absolute paths.

use crate::{
    AdvisoryAudience, AdvisoryEvidence, AdvisoryProducer, AdvisorySeverity, Event,
    GateFailureClass, GateResult, GateStatus, Lease, MergeQueueEntry, MergeStatus,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};

mod advisory;
mod conflicts;
mod gates;
mod history;
mod identity;
mod kinds;
mod resources;

pub use conflicts::derive_conflict_recommendations;
pub use gates::derive_gate_recommendations;
use gates::gate_recommendation;
pub(crate) use history::inspect_history_recommendations;
pub(crate) use history::recommendation_snapshot_from_store;
pub(crate) use history::recommendations_from_store;
use identity::evidence;
pub(crate) use identity::repository_relative;
use identity::safe_label;
pub(crate) use identity::stable_identity;
pub use resources::derive_isolation_resource_recommendations;

pub const RECOMMENDATION_SCHEMA_VERSION: u32 = 1;

pub const RECOMMENDATION_HISTORY_LIMIT: usize = 200;

pub const RECOMMENDATION_MIN_SAMPLES: usize = 3;

pub const RECOMMENDATION_GATE_HISTORY_LIMIT: usize = 500;

pub const RECOMMENDATION_DURATION_MIN_SAMPLES: usize = 10;

pub const RECOMMENDATION_SLOW_MEDIAN_MS: i64 = 30_000;

pub const RECOMMENDATION_SLOW_P95_MS: i64 = 120_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecommendationKind {
    RepeatedMergeConflict,
    SessionPassMergedFail,
    RepeatedInfrastructureFailure,
    SlowGate,
    RepeatedCacheBypass,
    OutOfLeaseWrites,
    UntrackedRuntimeArtifacts,
    ResourceContention,
    LeaseExpiration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecommendationConfidence {
    Medium,
    High,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaintainerRecommendation {
    pub identity: String,
    pub audience: AdvisoryAudience,
    pub producer: AdvisoryProducer,
    pub kind: RecommendationKind,
    pub severity: AdvisorySeverity,
    pub confidence: RecommendationConfidence,
    pub sample_count: usize,
    pub window_size: usize,
    pub paths: Vec<String>,
    pub evidence: Vec<AdvisoryEvidence>,
    pub remediation: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecommendationInspection {
    pub state: &'static str,
    pub reason: Option<String>,
    pub recommendations: Vec<MaintainerRecommendation>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecommendationSnapshot {
    pub recommendations: Vec<MaintainerRecommendation>,
    pub saturated_kinds: Vec<RecommendationKind>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: i64, status: MergeStatus, details: Option<&str>) -> MergeQueueEntry {
        MergeQueueEntry {
            id,
            session_id: id,
            head_commit: format!("{id:040x}"),
            base_commit: "0".repeat(40),
            status,
            merged_tree: None,
            details_json: details.map(str::to_owned),
            created_at: id,
            updated_at: id,
        }
    }

    fn gate_result(
        id: i64,
        gate: &str,
        tree: &str,
        status: GateStatus,
        failure_class: Option<GateFailureClass>,
        duration_ms: i64,
    ) -> GateResult {
        GateResult {
            id,
            gate_name: gate.into(),
            tree_hash: tree.into(),
            definition_hash: "d".repeat(64),
            status,
            failure_class,
            exit_code: None,
            duration_ms: Some(duration_ms),
            wait_duration_ms: None,
            first_output_ms: None,
            output_bytes: None,
            log_path: Some("/absolute/log/must-not-leak".into()),
            session_id: Some(1),
            created_at: id,
            cleared_at: None,
            cleared_reason: None,
            environment: crate::GateEnvironment::default(),
        }
    }

    fn event(id: i64, gate: &str) -> Event {
        Event {
            id,
            schema_version: 1,
            ts: id,
            kind: crate::events::GATE_CACHE_BYPASSED.into(),
            session_id: Some(1),
            payload_json: Some(
                serde_json::json!({"gate": gate, "tree": "f".repeat(40)}).to_string(),
            ),
        }
    }

    fn path_event(id: i64, kind: &str, path: &str) -> Event {
        Event {
            id,
            schema_version: 1,
            ts: id,
            kind: kind.into(),
            session_id: Some(1),
            payload_json: Some(serde_json::json!({"paths": [path]}).to_string()),
        }
    }

    #[test]
    fn repeated_conflicts_are_bounded_deterministic_and_path_safe() {
        let entries = vec![
            entry(
                5,
                MergeStatus::Conflict,
                Some(r#"{"conflicts":["src/a.rs","/tmp/secret"]}"#),
            ),
            entry(4, MergeStatus::Promoted, Some(r#"{"diff":"SECRET"}"#)),
            entry(
                3,
                MergeStatus::Conflict,
                Some(r#"{"conflicts":["src/a.rs","../escape"]}"#),
            ),
            entry(
                2,
                MergeStatus::Conflict,
                Some(r#"{"conflicts":["src/a.rs"]}"#),
            ),
        ];

        let first = derive_conflict_recommendations(&entries);
        let second = derive_conflict_recommendations(&entries);
        assert_eq!(first, second);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].audience, AdvisoryAudience::Maintainer);
        assert_eq!(first[0].producer, AdvisoryProducer::ConflictHistory);
        assert_eq!(first[0].sample_count, 3);
        assert_eq!(first[0].paths, ["src/a.rs"]);
        assert!(
            first[0]
                .identity
                .starts_with("history:repeated_merge_conflict:")
        );
        let json = serde_json::to_string(&first).unwrap();
        for forbidden in ["SECRET", "/tmp/secret", "../escape", "diff", "task"] {
            assert!(!json.contains(forbidden), "leaked {forbidden:?}");
        }
    }

    #[test]
    fn conflict_recommendations_require_three_samples() {
        let entries = vec![
            entry(
                2,
                MergeStatus::Conflict,
                Some(r#"{"conflicts":["src/a.rs"]}"#),
            ),
            entry(
                1,
                MergeStatus::Conflict,
                Some(r#"{"conflicts":["src/a.rs"]}"#),
            ),
        ];
        assert!(derive_conflict_recommendations(&entries).is_empty());
    }

    #[test]
    fn gate_reliability_uses_tree_provenance_statistics_and_bypass_events() {
        let gate = "workspace";
        let mut merges = Vec::new();
        let mut results = Vec::new();
        for id in 1..=3 {
            let tree = format!("{id:040x}");
            let mut merge = entry(id, MergeStatus::Rejected, None);
            merge.merged_tree = Some(tree.clone());
            merges.push(merge);
            results.push(gate_result(
                id,
                gate,
                &tree,
                GateStatus::Error,
                Some(GateFailureClass::Environment),
                130_000,
            ));
            results.push(gate_result(
                id + 10,
                gate,
                &format!("{:040x}", id + 10),
                GateStatus::Pass,
                None,
                130_000,
            ));
        }
        for id in 20..=23 {
            results.push(gate_result(
                id,
                gate,
                &format!("{id:040x}"),
                GateStatus::Pass,
                None,
                130_000,
            ));
        }
        let events = vec![event(3, gate), event(2, gate), event(1, gate)];

        let first = derive_gate_recommendations(&results, &merges, &events);
        let second = derive_gate_recommendations(&results, &merges, &events);
        assert_eq!(first, second);
        let kinds = first.iter().map(|item| item.kind).collect::<BTreeSet<_>>();
        assert_eq!(
            kinds,
            BTreeSet::from([
                RecommendationKind::SessionPassMergedFail,
                RecommendationKind::RepeatedInfrastructureFailure,
                RecommendationKind::SlowGate,
                RecommendationKind::RepeatedCacheBypass,
            ])
        );
        let json = serde_json::to_string(&first).unwrap();
        assert!(!json.contains("/absolute/log"));
        assert!(!json.contains("definition_hash"));
        assert!(!json.contains("output"));
    }

    #[test]
    fn cleared_gate_failures_do_not_drive_active_recommendations() {
        let gate = "workspace";
        let mut merges = Vec::new();
        let mut results = Vec::new();
        for id in 1..=3 {
            let tree = format!("{id:040x}");
            let mut merge = entry(id, MergeStatus::Promoted, None);
            merge.merged_tree = Some(tree.clone());
            merges.push(merge);

            let mut cleared = gate_result(
                id,
                gate,
                &tree,
                GateStatus::Fail,
                Some(GateFailureClass::TestFailure),
                100,
            );
            cleared.cleared_at = Some(id);
            cleared.cleared_reason = Some("operator invalidated this verdict".into());
            results.push(cleared);
            results.push(gate_result(
                id + 10,
                gate,
                &format!("{:040x}", id + 10),
                GateStatus::Pass,
                None,
                100,
            ));
        }

        assert!(
            derive_gate_recommendations(&results, &merges, &[]).is_empty(),
            "cleared failures must not be presented as active merged-tree failures"
        );
    }

    #[test]
    fn duration_recommendations_require_sufficient_samples() {
        let results = (1..RECOMMENDATION_DURATION_MIN_SAMPLES as i64)
            .map(|id| {
                gate_result(
                    id,
                    "slow",
                    &format!("{id:040x}"),
                    GateStatus::Pass,
                    None,
                    1_000_000,
                )
            })
            .collect::<Vec<_>>();
        assert!(derive_gate_recommendations(&results, &[], &[]).is_empty());
    }

    #[test]
    fn isolation_and_resource_history_is_bounded_typed_and_private() {
        let mut events = Vec::new();
        for id in 1..=3 {
            events.push(path_event(
                id,
                crate::events::GUARD_OUT_OF_LEASE_WRITE,
                "src/generated.rs",
            ));
            events.push(path_event(
                id + 10,
                crate::events::GUARD_UNTRACKED_ARTIFACT,
                "tmp/runtime.sock",
            ));
        }
        events.push(path_event(
            99,
            crate::events::GUARD_UNTRACKED_ARTIFACT,
            "/tmp/absolute-secret",
        ));
        let results = (1..=3)
            .map(|id| {
                gate_result(
                    id,
                    "database",
                    &format!("{id:040x}"),
                    GateStatus::Error,
                    Some(GateFailureClass::ResourceContention),
                    10,
                )
            })
            .collect::<Vec<_>>();
        let leases = (1..=3)
            .map(|id| Lease {
                id,
                session_id: id,
                path: "database/".into(),
                kind: crate::LeaseKind::Explicit,
                created_at: 1,
                expires_at: Some(5),
                released_at: None,
            })
            .collect::<Vec<_>>();

        let recommendations =
            derive_isolation_resource_recommendations(&events, &results, &leases, 10);
        let kinds = recommendations
            .iter()
            .map(|item| item.kind)
            .collect::<BTreeSet<_>>();
        assert_eq!(
            kinds,
            BTreeSet::from([
                RecommendationKind::OutOfLeaseWrites,
                RecommendationKind::UntrackedRuntimeArtifacts,
                RecommendationKind::ResourceContention,
                RecommendationKind::LeaseExpiration,
            ])
        );
        let json = serde_json::to_string(&recommendations).unwrap();
        assert!(!json.contains("/tmp/absolute-secret"));
        assert!(!json.contains("printf"));
        assert!(!json.contains("SECRET_OUTPUT"));
        assert!(!json.contains("environment"));
    }
}
