//! Reconciliation reports.

use super::*;

#[derive(Debug, Clone, serde::Serialize)]
pub struct OperationReconcileReport {
    pub operation: CoordinatedOperation,
    pub reason: String,
    /// How the outcome was chosen. Remote inspection only proposes an outcome;
    /// it never clears the write barrier by itself.
    pub source: &'static str,
    /// `succeeded` or `failed` when an operator chose an outcome or the exact
    /// remote refs support a proposal. Absent when remote evidence is mixed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    /// Whether this call actually moved the operation out of
    /// `outcome_unknown`.
    pub reconciled: bool,
    /// Exact refs and SHAs observed by the broker, when this was a remote
    /// inspection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationReconciliationState {
    NotRequired,
    Required,
    ReconciledSucceeded,
    ReconciledFailed,
}

impl OperationReconciliationState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotRequired => "not_required",
            Self::Required => "required",
            Self::ReconciledSucceeded => "reconciled_succeeded",
            Self::ReconciledFailed => "reconciled_failed",
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct OperationReconciliationRecovery {
    pub inspection: String,
    pub succeeded_command: String,
    pub failed_command: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct OperationReconciliation {
    pub state: OperationReconciliationState,
    pub required: bool,
    pub write_blocked: bool,
    /// The broker never turns an inspection result into an automatic retry.
    pub automatic_retry_allowed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence: Option<serde_json::Value>,
    /// Broker-collected exact-ref inspection proposal, separate from an
    /// operator's final outcome assertion.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_inspection: Option<serde_json::Value>,
    /// Provenance of a recorded final outcome, absent while the operation is
    /// still awaiting an operator decision.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operator_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery: Option<OperationReconciliationRecovery>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct OperationShowReport {
    pub operation: CoordinatedOperation,
    pub reconciliation: OperationReconciliation,
    /// `pending` while a journaled outcome waits to be recorded (the next
    /// writable broker command records it), otherwise `none`.
    pub outcome_journal: &'static str,
}

impl OperationShowReport {
    pub(super) fn from_operation(operation: CoordinatedOperation) -> Self {
        let details = operation
            .details_json
            .as_deref()
            .and_then(|details| serde_json::from_str::<serde_json::Value>(details).ok());
        let state = match operation.status {
            OperationStatus::OutcomeUnknown => OperationReconciliationState::Required,
            OperationStatus::ReconciledSucceeded => {
                OperationReconciliationState::ReconciledSucceeded
            }
            OperationStatus::ReconciledFailed => OperationReconciliationState::ReconciledFailed,
            _ => OperationReconciliationState::NotRequired,
        };
        let recovery = (state == OperationReconciliationState::Required).then(|| {
            let recovery = UnknownOutcomeRecovery::from_operation(&operation);
            OperationReconciliationRecovery {
                inspection: recovery.inspection_instruction(),
                succeeded_command: recovery.succeeded_command(),
                failed_command: recovery.failed_command(),
            }
        });
        let evidence = details
            .as_ref()
            .and_then(|details| {
                details
                    .get("push_reconciliation")
                    .or_else(|| details.get("create_reconciliation"))
            })
            .cloned();
        let remote_inspection = details
            .as_ref()
            .and_then(|details| details.get("remote_inspection"))
            .cloned();
        let source = details
            .as_ref()
            .and_then(|details| details.get("reconciliation"))
            .and_then(|reconciliation| reconciliation.get("source"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let operator_reason = details.as_ref().and_then(|details| {
            details
                .get("reconciliation")
                .and_then(|reconciliation| reconciliation.get("operator_reason"))
                .or_else(|| details.get("operator_reason"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        });
        Self {
            operation,
            outcome_journal: "none",
            reconciliation: OperationReconciliation {
                state,
                required: state == OperationReconciliationState::Required,
                write_blocked: state == OperationReconciliationState::Required,
                automatic_retry_allowed: false,
                evidence,
                remote_inspection,
                source,
                operator_reason,
                recovery,
            },
        }
    }
}
