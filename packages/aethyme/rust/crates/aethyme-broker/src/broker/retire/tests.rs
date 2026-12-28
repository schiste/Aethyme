//! Tests of checkout retirement, one file per topic.
//!
//! Fixtures more than one topic uses are imported here, so a topic file needs
//! only `use super::*`.

use super::*;
use archive_bound_fixture::{
    archive_bytes, bound_pass, change_archive_bound_state, forget_archive_bound_state, full_proofs,
    interrupted_pass, read_archive_bound_state, retired_then_landed, unowned_archive,
};
use std::process::Command;
use std::time::Duration;
use support::{
    archive_run, archives, closed, closed_with_dependencies, critical_memory, exclude_node_modules,
    fixture, git, git_status, is_cleaned, note_at, pending_trash_entry, retired_away,
    retired_with_archive, row_of, run, set_hook, stale_unconfirmable_trash_entry, strip_pass,
    write_branch_tombstone,
};

mod archive_bound_fixture;
mod archive_restore;
mod archive_size_bound;
mod archive_sizes;
mod catchup_lane;
mod commit_pins;
mod dependency_strip;
mod finish_moves;
mod holders;
mod idle_backoff;
mod idle_strip;
mod inline_retirement;
mod judgement;
mod lane_process;
mod late_changes;
mod leftovers;
mod remembered_keeps;
mod restore_reports;
mod run_shares;
mod support;
mod tombstones;
mod trash_drain;
mod trash_ledger;
mod verification_slots;
