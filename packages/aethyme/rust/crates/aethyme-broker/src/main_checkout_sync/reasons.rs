//! Names of the reasons a sync holds back.

use super::*;

impl SyncReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LocalChangesOverlap => "local_changes_overlap",
            Self::NotOnDefaultBranch => "not_on_default_branch",
            Self::Detached => "detached",
            Self::LocalCommits => "local_commits",
            Self::OperationInProgress => "operation_in_progress",
            Self::HiddenLocalState => "hidden_local_state",
            Self::LiveSession => "live_session",
            Self::GitRefused => "git_refused",
            Self::ChangedDuringPreflight => "changed_during_preflight",
            Self::InspectionFailed => "inspection_failed",
            Self::FetchFailed => "fetch_failed",
            Self::Disabled => "disabled",
            Self::Interrupted => "interrupted",
            Self::FiltersConfigured => "filters_configured",
            Self::DeferredToBackground => "deferred_to_background",
        }
    }

    /// The phase counter recording one held attempt for this reason.
    pub(super) fn counter(self) -> &'static str {
        match self {
            Self::LocalChangesOverlap => "main_checkout_sync_held_local_changes_overlap",
            Self::NotOnDefaultBranch => "main_checkout_sync_held_not_on_default_branch",
            Self::Detached => "main_checkout_sync_held_detached",
            Self::LocalCommits => "main_checkout_sync_held_local_commits",
            Self::OperationInProgress => "main_checkout_sync_held_operation_in_progress",
            Self::HiddenLocalState => "main_checkout_sync_held_hidden_local_state",
            Self::LiveSession => "main_checkout_sync_held_live_session",
            Self::GitRefused => "main_checkout_sync_held_git_refused",
            Self::ChangedDuringPreflight => "main_checkout_sync_held_changed_during_preflight",
            Self::InspectionFailed => "main_checkout_sync_held_inspection_failed",
            Self::FetchFailed => "main_checkout_sync_held_fetch_failed",
            Self::Disabled => "main_checkout_sync_held_disabled",
            Self::Interrupted => "main_checkout_sync_held_interrupted",
            Self::FiltersConfigured => "main_checkout_sync_held_filters_configured",
            Self::DeferredToBackground => "main_checkout_sync_held_deferred_to_background",
        }
    }
}
