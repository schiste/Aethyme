//! The artifact worker as a process: its lock, host slots, binaries and priority.

use super::*;

mod binaries;
mod host_deleter_slot;
mod host_worker_slot;
mod io_priority;
mod pacing_hooks;
mod priority;
mod run_directory;
mod runtime_checks;
mod spawn_setup;
mod suppression;
mod worker_lock;

#[cfg(test)]
pub(super) use binaries::newer_installed_pair;
pub(super) use binaries::{
    artifact_worker_binaries, note_continuation_upgrade, running_worker_binaries,
};
pub(super) use host_deleter_slot::host_deleter_lock_directory;
pub(crate) use host_deleter_slot::{
    HostDeleterSlot, measurement_host_lock_directory, wait_for_host_deleter_slot,
};
pub(crate) use host_worker_slot::{
    HostWorkerSlot, host_artifact_worker_is_running_in, try_host_artifact_worker_slot,
    try_host_artifact_worker_slot_in,
};
pub(crate) use io_priority::{
    git_child_wants_ordinary_io, raise_trash_deleter_priority, set_trash_deleter_io_yield,
    trash_deleter_io_switch,
};
pub(crate) use pacing_hooks::{
    current_io_policy, install_unattended_deletion_pacing, set_storage_migration_io,
};
pub(crate) use priority::{
    lower_artifact_worker_priority, raise_git_child_before_exec, raise_retirement_lane_priority,
    raise_scheduled_sweep_priority,
};
pub(super) use run_directory::{ARTIFACT_SWEEP_WORKER_LOCK_RELPATH, real_broker_run_dir};
use run_directory::{artifact_sweep_worker_lock_path, worker_path_error};
pub(crate) use runtime_checks::artifact_worker_runtime_is_aligned;
pub(super) use runtime_checks::worker_retry_pending;
pub(super) use spawn_setup::configure_artifact_worker_process_group;
use spawn_setup::worker_binary_version;
pub(super) use suppression::artifact_worker_process_is_suppressed;
pub(crate) use suppression::background_process_is_suppressed;
#[cfg(test)]
pub(super) use worker_lock::artifact_sweep_worker_lock_file;
#[cfg(test)]
pub(crate) use worker_lock::{HARD_RETRY_BETWEEN_SLICES, acquire_artifact_sweep_worker_lock};
pub(crate) use worker_lock::{
    take_artifact_sweep_worker_lock_after_handoff, try_artifact_sweep_worker_lock,
};
