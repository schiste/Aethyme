//! Stable names of the reasons abandonment keeps a session.

use super::*;

impl AbandonmentKeepReason {
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::WindowDisabled => "window_disabled",
            Self::Changed => "changed",
            Self::SessionPidAlive => "session_pid_alive",
            Self::FollowUpProtected => "follow_up_protected",
            Self::WorktreeActivityUnavailable => "worktree_activity_unavailable",
            Self::RecentActivity => "recent_activity",
            Self::WorkClassNotDue => "work_class_not_due",
            Self::HolderUnknown => "holder_unknown",
            Self::HolderProcessTableDenied => "holder_process_table_denied",
            Self::HolderAliveCurrent => "holder_alive_current",
            Self::HolderRecordUnavailable => "holder_record_unavailable",
            Self::HolderSharedService => "holder_shared_service",
            Self::TaskLeaseCurrent => "task_lease_current",
            Self::OperationGuardBusy => "operation_guard_busy",
            Self::OperationGuardUnavailable => "operation_guard_unavailable",
            Self::StartReserved => "start_reserved",
            Self::LifecycleBusy => "lifecycle_busy",
            Self::DeadlineReached => "deadline_reached",
            Self::CloseClaimBudget => "close_claim_budget",
            Self::WorkingTreeNotExamined => "working_tree_not_examined",
            Self::GateRunning => "gate_running",
            Self::GatesUnknown => "gates_unknown",
            Self::OperationUnresolved => "operation_unresolved",
            Self::OperationsUnknown => "operations_unknown",
            Self::MergeQueueActive => "merge_queue_active",
            Self::MergeQueueUnknown => "merge_queue_unknown",
            Self::PreparationInProgress => "preparation_in_progress",
            Self::PreparationInvalid => "preparation_invalid",
            Self::PreparationUnknown => "preparation_unknown",
            Self::CheckoutNotDirectory => "checkout_not_directory",
            Self::ArtifactProducerActive => "artifact_producer_active",
            Self::ArtifactProtocolUnavailable => "artifact_protocol_unavailable",
            Self::LegacyArtifactMarkers => "legacy_artifact_markers",
            Self::OpenFilesInCheckout => "open_files_in_checkout",
            Self::OpenFilesUnavailable => "open_files_unavailable",
            Self::OpenFilesThrottled => "open_files_throttled",
            Self::LeaseHeld => "lease_held",
            Self::LeaseUnavailable => "lease_unavailable",
            Self::DatabaseBusy => "database_busy",
            Self::PolicyUnavailable => "policy_unavailable",
            Self::LandedDeclined => "landed_declined",
            Self::NoWorkAdopted => "no_work_adopted",
            Self::NoWorkSessionCommits => "no_work_session_commits",
            Self::NoWorkWorktreeDirty => "no_work_worktree_dirty",
            Self::NoWorkHolderUnbound => "no_work_holder_unbound",
            Self::NoWorkHolderAlive => "no_work_holder_alive",
            Self::NoWorkHolderGoneRecently => "no_work_holder_gone_recently",
            Self::NoWorkExplicitClaim => "no_work_explicit_claim",
            Self::NoWorkMergeQueue => "no_work_merge_queue",
            Self::NoWorkPullRequestOpen => "no_work_pull_request_open",
            Self::NoWorkPullRequestUnknown => "no_work_pull_request_unknown",
            Self::Unrecorded => "unrecorded",
        }
    }

    /// The `phase_counts` name one abandonment-window keep adds to the
    /// command's metrics.
    pub(crate) const fn telemetry_name(self) -> &'static str {
        match self {
            Self::WindowDisabled => "session_abandonment_kept_window_disabled",
            Self::Changed => "session_abandonment_kept_changed",
            Self::SessionPidAlive => "session_abandonment_kept_session_pid_alive",
            Self::FollowUpProtected => "session_abandonment_kept_follow_up_protected",
            Self::WorktreeActivityUnavailable => {
                "session_abandonment_kept_worktree_activity_unavailable"
            }
            Self::RecentActivity => "session_abandonment_kept_recent_activity",
            Self::WorkClassNotDue => "session_abandonment_kept_work_class_not_due",
            Self::HolderUnknown => "session_abandonment_kept_holder_unknown",
            Self::HolderProcessTableDenied => {
                "session_abandonment_kept_holder_process_table_denied"
            }
            Self::HolderAliveCurrent => "session_abandonment_kept_holder_alive_current",
            Self::HolderRecordUnavailable => "session_abandonment_kept_holder_record_unavailable",
            Self::HolderSharedService => "session_abandonment_kept_holder_shared_service",
            Self::TaskLeaseCurrent => "session_abandonment_kept_task_lease_current",
            Self::OperationGuardBusy => "session_abandonment_kept_operation_guard_busy",
            Self::OperationGuardUnavailable => {
                "session_abandonment_kept_operation_guard_unavailable"
            }
            Self::StartReserved => "session_abandonment_kept_start_reserved",
            Self::LifecycleBusy => "session_abandonment_kept_lifecycle_busy",
            Self::DeadlineReached => "session_abandonment_kept_deadline_reached",
            Self::CloseClaimBudget => "session_abandonment_kept_close_claim_budget",
            Self::WorkingTreeNotExamined => "session_abandonment_kept_working_tree_not_examined",
            Self::GateRunning => "session_abandonment_kept_gate_running",
            Self::GatesUnknown => "session_abandonment_kept_gates_unknown",
            Self::OperationUnresolved => "session_abandonment_kept_operation_unresolved",
            Self::OperationsUnknown => "session_abandonment_kept_operations_unknown",
            Self::MergeQueueActive => "session_abandonment_kept_merge_queue_active",
            Self::MergeQueueUnknown => "session_abandonment_kept_merge_queue_unknown",
            Self::PreparationInProgress => "session_abandonment_kept_preparation_in_progress",
            Self::PreparationInvalid => "session_abandonment_kept_preparation_invalid",
            Self::PreparationUnknown => "session_abandonment_kept_preparation_unknown",
            Self::CheckoutNotDirectory => "session_abandonment_kept_checkout_not_directory",
            Self::ArtifactProducerActive => "session_abandonment_kept_artifact_producer_active",
            Self::ArtifactProtocolUnavailable => {
                "session_abandonment_kept_artifact_protocol_unavailable"
            }
            Self::LegacyArtifactMarkers => "session_abandonment_kept_legacy_artifact_markers",
            Self::OpenFilesInCheckout => "session_abandonment_kept_open_files_in_checkout",
            Self::OpenFilesUnavailable => "session_abandonment_kept_open_files_unavailable",
            Self::OpenFilesThrottled => "session_abandonment_kept_open_files_throttled",
            Self::LeaseHeld => "session_abandonment_kept_lease_held",
            Self::LeaseUnavailable => "session_abandonment_kept_lease_unavailable",
            Self::DatabaseBusy => "session_abandonment_kept_database_busy",
            Self::PolicyUnavailable => "session_abandonment_kept_policy_unavailable",
            Self::LandedDeclined => "session_abandonment_kept_landed_declined",
            Self::NoWorkAdopted => "session_abandonment_kept_no_work_adopted",
            Self::NoWorkSessionCommits => "session_abandonment_kept_no_work_session_commits",
            Self::NoWorkWorktreeDirty => "session_abandonment_kept_no_work_worktree_dirty",
            Self::NoWorkHolderUnbound => "session_abandonment_kept_no_work_holder_unbound",
            Self::NoWorkHolderAlive => "session_abandonment_kept_no_work_holder_alive",
            Self::NoWorkHolderGoneRecently => {
                "session_abandonment_kept_no_work_holder_gone_recently"
            }
            Self::NoWorkExplicitClaim => "session_abandonment_kept_no_work_explicit_claim",
            Self::NoWorkMergeQueue => "session_abandonment_kept_no_work_merge_queue",
            Self::NoWorkPullRequestOpen => "session_abandonment_kept_no_work_pull_request_open",
            Self::NoWorkPullRequestUnknown => {
                "session_abandonment_kept_no_work_pull_request_unknown"
            }
            Self::Unrecorded => "session_abandonment_kept_unrecorded",
        }
    }

    /// The `phase_counts` name one no-work-lane keep adds: its own counter
    /// for each no-work condition and for the shared running-work checks the
    /// lane relies on, one bucket for every other keep.
    pub(crate) const fn no_work_telemetry_name(self) -> &'static str {
        match self {
            Self::NoWorkAdopted => "session_no_work_kept_adopted",
            Self::NoWorkSessionCommits => "session_no_work_kept_session_commits",
            Self::NoWorkWorktreeDirty => "session_no_work_kept_worktree_dirty",
            Self::NoWorkHolderUnbound => "session_no_work_kept_holder_unbound",
            Self::NoWorkHolderAlive => "session_no_work_kept_holder_alive",
            Self::NoWorkHolderGoneRecently => "session_no_work_kept_holder_gone_recently",
            Self::NoWorkExplicitClaim => "session_no_work_kept_explicit_claim",
            Self::NoWorkMergeQueue => "session_no_work_kept_merge_queue",
            Self::NoWorkPullRequestOpen => "session_no_work_kept_pull_request_open",
            Self::NoWorkPullRequestUnknown => "session_no_work_kept_pull_request_unknown",
            Self::OperationUnresolved => "session_no_work_kept_operation_unresolved",
            Self::PreparationInProgress => "session_no_work_kept_preparation_in_progress",
            Self::RecentActivity => "session_no_work_kept_recent_activity",
            Self::HolderUnknown | Self::HolderProcessTableDenied => {
                "session_no_work_kept_holder_unknown"
            }
            _ => "session_no_work_kept_other",
        }
    }
}
