//! The counter name of each outcome.

use super::*;

pub(super) fn removed_counter(class: &str) -> &'static str {
    match class {
        SESSION_SCRATCH_BUILD => "storage_artifact_age_session_scratch_build_removed",
        _ => "storage_artifact_age_main_checkout_target_removed",
    }
}

pub(super) fn pruned_counter(class: &str) -> &'static str {
    match class {
        SESSION_SCRATCH_BUILD => "storage_artifact_age_session_scratch_build_pruned_unit",
        _ => "storage_artifact_age_main_checkout_target_pruned_unit",
    }
}

pub(super) fn kept_in_use_counter(class: &str) -> &'static str {
    match class {
        SESSION_SCRATCH_BUILD => "storage_artifact_age_session_scratch_build_kept_in_use",
        _ => "storage_artifact_age_main_checkout_target_kept_in_use",
    }
}

pub(super) fn kept_unproven_counter(class: &str) -> &'static str {
    match class {
        SESSION_SCRATCH_BUILD => "storage_artifact_age_session_scratch_build_kept_unproven",
        _ => "storage_artifact_age_main_checkout_target_kept_unproven",
    }
}
