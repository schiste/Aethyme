//! Recording what a train did.

use super::*;

impl Broker {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_train_pr_push_events(
        &mut self,
        root: &Path,
        train_id: &str,
        branch: &str,
        base_sha: &str,
        head_sha: &str,
        gate_run_id: &str,
        session_ids: &[i64],
        candidates: &[crate::store::VerifiedTrainSession],
        outcome: crate::audit::BrokerOutcome,
        duration_ms: i64,
        pr_url: Option<&str>,
        pr_number: Option<i64>,
    ) {
        let metadata = serde_json::json!({
            "branch": branch,
            "transport": "jj",
            "pr_number": pr_number,
            "pr_url": pr_url,
            "session_ids": session_ids,
            "batch_size": candidates.len(),
            "gate_run_id": gate_run_id,
            "bookmark": branch,
            "push_transport": "jj",
        });
        let mut train_event = crate::audit::NewBrokerEvent::new(
            crate::audit::BrokerStage::PrPush,
            outcome,
            duration_ms,
        );
        train_event.trace_id = Some(format!("train:{train_id}"));
        train_event.train_id = Some(train_id.to_owned());
        train_event.base_target_sha = Some(base_sha.to_owned());
        train_event.head_commit_sha = Some(head_sha.to_owned());
        train_event.metadata = metadata.clone();
        crate::warn_unrecorded(
            "record train pull request publication",
            self.store().record_broker_event(root, train_event),
        );
        for candidate in candidates {
            let mut event = crate::audit::NewBrokerEvent::new(
                crate::audit::BrokerStage::PrPush,
                outcome,
                duration_ms,
            );
            event.session_id = Some(candidate.session_id);
            event.trace_id = Some(candidate.trace_id.clone());
            event.train_id = Some(train_id.to_owned());
            event.jj_change_id = Some(candidate.jj_change_id.clone());
            event.base_target_sha = Some(base_sha.to_owned());
            event.head_commit_sha = Some(head_sha.to_owned());
            event.metadata = metadata.clone();
            crate::warn_unrecorded(
                "record session train pull request publication",
                self.store().record_broker_event(root, event),
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_train_gate_events(
        &mut self,
        root: &Path,
        train_id: &str,
        gate_run_id: &str,
        base_sha: &str,
        head_sha: &str,
        candidates: &[crate::store::VerifiedTrainSession],
        outcomes: &[crate::gates::GateRunOutcome],
        bisection: bool,
    ) {
        for outcome in outcomes {
            let event_outcome = match outcome.status.as_str() {
                "pass" => crate::audit::BrokerOutcome::Ok,
                "fail" => crate::audit::BrokerOutcome::GateFailed,
                _ => crate::audit::BrokerOutcome::Error,
            };
            let mut event = crate::audit::NewBrokerEvent::new(
                crate::audit::BrokerStage::GateRun,
                event_outcome,
                outcome.duration_ms.unwrap_or_default(),
            );
            event.trace_id = Some(format!("train:{train_id}"));
            event.train_id = Some(train_id.to_owned());
            event.base_target_sha = Some(base_sha.to_owned());
            event.head_commit_sha = Some(head_sha.to_owned());
            event.metadata = serde_json::json!({
                "gate_run_id": gate_run_id,
                "gate": outcome.gate,
                "status": outcome.status.as_str(),
                "cached": outcome.cached,
                "bisection": bisection,
                "session_ids": candidates.iter().map(|item| item.session_id).collect::<Vec<_>>(),
                "trace_ids": candidates.iter().map(|item| item.trace_id.as_str()).collect::<Vec<_>>(),
            });
            crate::warn_unrecorded(
                "record train gate telemetry",
                self.store().record_broker_event(root, event),
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_train_gate_error(
        &mut self,
        root: &Path,
        train_id: &str,
        gate_run_id: &str,
        base_sha: &str,
        head_sha: &str,
        candidates: &[crate::store::VerifiedTrainSession],
        bisection: bool,
        duration_ms: i64,
        error: &BrokerOpError,
    ) {
        let mut event = crate::audit::NewBrokerEvent::new(
            crate::audit::BrokerStage::GateRun,
            crate::audit::BrokerOutcome::Error,
            duration_ms,
        );
        event.trace_id = Some(format!("train:{train_id}"));
        event.train_id = Some(train_id.to_owned());
        event.base_target_sha = Some(base_sha.to_owned());
        event.head_commit_sha = Some(head_sha.to_owned());
        event.metadata = serde_json::json!({
            "gate_run_id": gate_run_id,
            "status": "error",
            "error": error.to_string(),
            "bisection": bisection,
            "session_ids": candidates.iter().map(|item| item.session_id).collect::<Vec<_>>(),
            "trace_ids": candidates.iter().map(|item| item.trace_id.as_str()).collect::<Vec<_>>(),
        });
        crate::warn_unrecorded(
            "record failed train gate telemetry",
            self.store().record_broker_event(root, event),
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_train_bisection(
        &mut self,
        root: &Path,
        train_id: &str,
        base_sha: &str,
        culprit: &crate::store::VerifiedTrainSession,
        files: &[String],
        reason: &str,
        duration_ms: i64,
    ) {
        let mut event = crate::audit::NewBrokerEvent::new(
            crate::audit::BrokerStage::TrainBisect,
            crate::audit::BrokerOutcome::Bisected,
            duration_ms,
        );
        event.session_id = Some(culprit.session_id);
        event.trace_id = Some(culprit.trace_id.clone());
        event.train_id = Some(train_id.to_owned());
        event.jj_change_id = Some(culprit.jj_change_id.clone());
        event.base_target_sha = Some(base_sha.to_owned());
        event.head_commit_sha = Some(culprit.verified_head.clone());
        event.files_touched_count = i64::try_from(files.len()).unwrap_or(i64::MAX);
        event.conflicted_files = files.to_vec();
        event.metadata = serde_json::json!({
            "culprit_session_id": culprit.session_id,
            "reason": reason,
            "rebase_count": self.store_ref().session_vcs_counts(culprit.session_id).map(|counts| counts.0).unwrap_or_default(),
            "ejected": true,
        });
        crate::warn_unrecorded(
            "record train bisection attribution",
            self.store().record_broker_event(root, event),
        );
        write_train_action_required(culprit, train_id, reason, files);
    }
}
