use super::*;
pub(super) use crate::bounded_output::tail_lines;

mod activity;
mod checkouts;
mod config_advice;
mod details;
mod drift_advice;
mod formatting;
mod gate_failures;
mod headroom;
mod integration_notices;
mod kernel_pid;
mod pid;
mod promotion_advice;
mod repair_run;
mod repair_steps;
mod retention;
mod submit_advice;
mod summary;
mod worktree_advice;
mod worktree_dirs;
mod worktree_setup;

pub(crate) use activity::checked_worktree_activity;
pub(super) use activity::checked_worktree_metadata_ms;
pub(super) use activity::worktree_activity_ms;
pub(super) use checkouts::CheckoutInspection;
#[cfg(test)]
use checkouts::checkout_inspection_error;
pub(super) use checkouts::inspect_session_checkouts;
pub(super) use config_advice::overlap_pair_advice;
pub(super) use config_advice::retention_config_advice;
pub(super) use details::details_i64_array;
pub(super) use details::details_string_array;
pub(crate) use details::details_string_value;
pub(super) use details::queue_evidence;
pub(super) use drift_advice::budget_cut_advice;
pub(super) use drift_advice::checkout_drift_advice;
pub(super) use drift_advice::dirty_session_count;
pub(super) use formatting::now_ms;
pub(super) use formatting::path_evidence;
pub(super) use formatting::short_commit;
pub(super) use gate_failures::GateFailure;
pub(super) use gate_failures::gate_failures;
#[cfg(test)]
pub(super) use headroom::DISK_LOW_WARNING_MULTIPLE;
pub(super) use headroom::GateHeadroom;
#[cfg(test)]
pub(super) use headroom::HeadroomReading;
pub(super) use headroom::gate_headroom_advice;
pub(super) use headroom::lowest_headroom_with;
pub(super) use integration_notices::break_glass_removed_advice;
pub(super) use integration_notices::integration_summary_phrase;
pub(crate) use integration_notices::plural_word;
pub(super) use integration_notices::promotion_removed_advice;
pub(super) use kernel_pid::kernel_pid_alive;
pub(crate) use pid::pid_alive;
pub(crate) use pid::session_pid_alive;
pub(super) use promotion_advice::graph_integrity_advice;
pub(super) use promotion_advice::promoted_clean_finish_advice;
pub(super) use promotion_advice::promoted_conflict_advice;
pub(super) use promotion_advice::session_off_remote_work;
pub(super) use repair_run::combined_repair_tail;
pub(super) use repair_run::execute_version_repair_steps;
pub(super) use repair_run::local_cli_repair_commands;
pub(crate) use repair_run::shell_quote;
pub(super) use repair_steps::RepairCommandOutput;
pub(super) use repair_steps::RepairStepSpec;
pub(super) use repair_steps::active_version_matches;
pub(super) use repair_steps::cargo_install_bin_dir;
pub(super) use repair_steps::local_cli_repair_step_specs;
pub(super) use retention::UNCLAIMED_EVIDENCE_LIMIT;
pub(super) use retention::cleanup_retention_severity;
pub(super) use retention::cleanup_retention_warning;
pub(super) use retention::closed_worktree_evidence;
pub(super) use retention::unclaimed_worktree_severity;
pub(super) use submit_advice::conflict_submit_advice;
pub(super) use submit_advice::deferred_submit_advice;
pub(super) use submit_advice::rejected_submit_advice;
pub(crate) use submit_advice::submission_was_deferred;
pub(super) use summary::OverlapPairCounts;
pub(super) use summary::baseline_label;
pub(super) use summary::status_summary;
pub(super) use worktree_advice::dirty_worktree_advice;
pub(super) use worktree_advice::unpushed_work_advice;
pub(crate) use worktree_dirs::directory_size_without_following_links;
pub(crate) use worktree_dirs::is_orphaned_worktree_directory;
pub(super) use worktree_dirs::is_real_directory;
pub(super) use worktree_dirs::is_worktree_root_infrastructure;
pub(crate) use worktree_setup::WORKTREE_CARGO_CONFIG;
use worktree_setup::checked_git_common_dir;
pub(crate) use worktree_setup::slugify;
pub(super) use worktree_setup::write_worktree_build_defaults;

#[cfg(test)]
mod checkout_inspection_error_tests {
    use super::{CheckoutInspection, checkout_inspection_error};

    #[test]
    fn a_git_timeout_is_an_unknown_checkout_not_a_clean_or_unreadable_one() {
        let inspection = checkout_inspection_error(crate::GitError::timed_out_before_start(
            "status --porcelain",
            None,
            std::time::Duration::ZERO,
        ));

        assert_eq!(inspection, CheckoutInspection::NotInspected);
    }

    #[test]
    fn a_non_timeout_git_error_remains_unreadable() {
        let inspection = checkout_inspection_error(crate::GitError::Git {
            args: "status --porcelain".into(),
            stderr: "repository unavailable".into(),
        });

        assert_eq!(inspection, CheckoutInspection::Unreadable);
    }
}
