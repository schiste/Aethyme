//! Tests of automatic checkout removal, one file per topic.
//!
//! Fixtures more than one topic uses are imported here, so a topic file needs
//! only `use super::*`.

use super::cohort_identity_checks::cohort_identity_still_holds;
use super::cohort_scan_limits::{
    AFTER_REMOVAL_COHORT_HOOK, COHORT_SCAN_LIMITS, GIT_REMOVAL_FAILS_PART_WAY, PUT_OFF_CURSOR_RACE,
    RETIREMENT_EXHAUSTS_ITS_SHARE, SELECTION_EXHAUSTS_ITS_SHARE,
};
use super::empty_directory_checks::EMPTY_IGNORED_DIRECTORY_DEPTH_LIMIT;
use super::gate_witness_verdict::{GateAttribution, attribute_gate_witness};
use super::lap_order::auto_cleanup_lap_range;
use super::live_path_resolution::resolve_worktree_paths_until;
use super::not_due_memo::clamp_not_due;
use super::plan_types::group_closed_checkout_sessions;
use super::proof_git_seam::{
    PROOF_GIT_OUTPUT_LIMIT_FOR_TEST, PROOF_GIT_PROGRAM_FOR_TEST, proof_git_seam_active,
};
use super::reproof_verdict::{
    OWNERSHIP_REPROOF_REFUSAL_COUNTERS, REGISTRATION_REFUSAL, REPROOF_HEAD_MOVED,
};
use super::*;
#[cfg(all(unix, any(target_os = "linux", target_os = "macos")))]
use marker_fixture::{ArtifactUseReconcileFixture, HandoverEvidence};
#[cfg(unix)]
use pressure_fixture::{
    install_scripted_pacer, install_scripted_pacer_at, install_unlimited_scripted_pacer,
    load_pressure, memory_and_load_pressure, memory_pressure,
};
#[cfg(unix)]
use reproof_fixture::{RenumberFixture, rewrite_spawn_witness};
#[cfg(unix)]
use std::process::Command;
use support::{CACHEDIR_TAG, classify, touch};
#[cfg(unix)]
use support::{
    age_open_session, age_session_activity, checkout_head_of, closed_checkout_with_notes,
    closed_landed_checkout, closed_priority_fixture, git, kept_for, landed_lane_fixture,
    landed_lane_session, limit_checkouts_to_one, quiet_with_gone_holder,
    record_merged_pull_request, retirement_fixture, slice_allowing,
};

mod apply_rechecks;
#[cfg(unix)]
mod capacity_slices;
#[cfg(unix)]
mod checkout_usage;
#[cfg(unix)]
mod cohorts;
mod decline_memo;
#[cfg(unix)]
mod empty_directories;
mod gate_checks;
#[cfg(unix)]
mod gone_holders;
mod ignored_blockers;
mod ignored_directories;
mod ignored_files;
mod interrupted_removal;
#[cfg(unix)]
mod keep_memo;
#[cfg(unix)]
mod landed_lane;
mod likely_landed;
mod live_paths;
#[cfg(unix)]
mod load_slices;
#[cfg(unix)]
mod marker_apply;
#[cfg(all(unix, any(target_os = "linux", target_os = "macos")))]
mod marker_fixture;
#[cfg(all(unix, any(target_os = "linux", target_os = "macos")))]
mod marker_review;
#[cfg(unix)]
mod memory_slices;
mod planner;
mod policy;
#[cfg(unix)]
mod pressure_fixture;
mod priority_groups;
mod proof_listings;
mod removal_lanes;
mod reproof_evidence;
#[cfg(unix)]
mod reproof_fixture;
#[cfg(unix)]
mod reproof_removal;
mod reproof_verdict;
mod session_retirement;
#[cfg(unix)]
mod steady_removal;
mod support;
#[cfg(all(unix, any(target_os = "linux", target_os = "macos")))]
mod unattended_markers;
