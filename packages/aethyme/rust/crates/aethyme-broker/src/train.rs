//! Local, JJ-backed integration trains and their publication audit trail.

use crate::operations::{CoordinatedCommand, QueueWait};
use crate::session_push::tracked_default;
use crate::{Broker, BrokerOpError, GitRepo, OperationEffect, OperationProvider};
use std::fs::{File, OpenOptions};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

mod action_required;
mod conflicts;
mod create;
mod events;
mod gates;
mod isolation;
mod publish;
mod ref_updates;
mod setup;

use action_required::write_train_action_required;
use conflicts::changed_paths;
use conflicts::conflict_change_ids;
use conflicts::conflict_files;
use conflicts::jj_output;
use gates::train_gate_decision;
use gates::train_gate_is_incomplete;
use isolation::incomplete_gate_names;
use isolation::isolate_train_failure;
use ref_updates::materialize_gate_head;
use ref_updates::set_train_revision;
use setup::configured_train_size;
use setup::elapsed_ms;
use setup::integration_train_lock;
use setup::new_train_id;

static NEXT_TRAIN_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, serde::Serialize)]
pub struct IntegrationTrainReport {
    pub train_id: String,
    pub session_ids: Vec<i64>,
    pub base_target_sha: String,
    pub head_commit_sha: String,
    pub branch: String,
    pub gate_run_id: String,
    pub gate_outcomes: Vec<crate::gates::GateRunOutcome>,
    pub pr_url: String,
    pub pr_number: Option<i64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TrainGateDecision {
    Pass,
    Fail,
    Incomplete,
}

fn train_refused(reason: impl Into<String>) -> BrokerOpError {
    BrokerOpError::SessionPushRefused {
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate(status: crate::GateStatus) -> crate::gates::GateRunOutcome {
        crate::gates::GateRunOutcome {
            gate: "test".into(),
            run_id: None,
            tree_hash: String::new(),
            definition_hash: String::new(),
            cache_provenance: None,
            resource_lease: None,
            managed_cache: None,
            broker_database: None,
            status,
            failure_class: None,
            cached: false,
            exit_code: None,
            duration_ms: Some(1),
            wait_duration_ms: None,
            first_output_ms: None,
            output_bytes: None,
            log_path: None,
            environment: crate::GateEnvironment::default(),
            host_fault: false,
            environment_text_test_failure: false,
        }
    }

    fn candidate(session_id: i64) -> crate::store::VerifiedTrainSession {
        crate::store::VerifiedTrainSession {
            session_id,
            worktree_path: format!("/worktree/{session_id}"),
            jj_change_id: format!("change-{session_id}"),
            trace_id: format!("trace-{session_id}"),
            verified_head: format!("head-{session_id}"),
        }
    }

    #[test]
    fn train_bisection_only_attributes_completed_gate_failures() {
        assert_eq!(
            train_gate_decision(&[gate(crate::GateStatus::Pass)]),
            TrainGateDecision::Pass
        );
        assert_eq!(
            train_gate_decision(&[gate(crate::GateStatus::Fail)]),
            TrainGateDecision::Fail
        );
        assert_eq!(
            train_gate_decision(&[gate(crate::GateStatus::Error)]),
            TrainGateDecision::Incomplete
        );
        assert_eq!(
            train_gate_decision(&[gate(crate::GateStatus::Cancelled)]),
            TrainGateDecision::Incomplete
        );
        let mut fault = gate(crate::GateStatus::Fail);
        fault.host_fault = true;
        assert_eq!(train_gate_decision(&[fault]), TrainGateDecision::Incomplete);
    }

    #[test]
    fn interaction_bisection_preserves_unrelated_sessions_on_both_halves() {
        let candidates = (1..=8).map(candidate).collect::<Vec<_>>();
        let reproduces = |subset: &[crate::store::VerifiedTrainSession]| {
            let ids = subset
                .iter()
                .map(|item| item.session_id)
                .collect::<Vec<_>>();
            Ok((ids.contains(&2) && ids.contains(&5)).then_some(ids))
        };
        let (index, minimal) =
            isolate_train_failure(&candidates, (1..=8).collect(), reproduces).unwrap();
        assert_eq!(candidates[index].session_id, 5);
        assert_eq!(minimal, [2, 5]);
    }

    #[test]
    fn integration_train_lock_excludes_concurrent_assembly() {
        let repository = tempfile::tempdir().unwrap();
        let lock = integration_train_lock(repository.path()).unwrap();
        assert!(integration_train_lock(repository.path()).is_err());
        drop(lock);
        assert!(integration_train_lock(repository.path()).is_ok());
    }
}
