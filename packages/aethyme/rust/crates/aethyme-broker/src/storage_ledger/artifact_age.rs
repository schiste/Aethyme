//! The host-wide artifact max age (`[budget] artifact_max_age_hours`,
//! default 24, `0` off) for what lives outside the ledger's own classes.
//!
//! The ledger's classes apply it themselves: gate cache entries unused for
//! the max age go whatever the budget ([`super::evict::gate_entry_expired`]),
//! and superseded local build units are pruned out of every gate cache each
//! pass ([`super::gate_prune`]). The idle strip removes the Cargo targets of
//! sessions idle for the max age (`broker::strip_idle`). This step covers
//! the rest, each pass, within one deadline:
//!
//! - **Cargo targets in session scratch directories**
//!   (`<worktree root>/.aethyme-session-scratch/s<id>-*/` and one level
//!   below), only in a container carrying the broker's scratch marker;
//! - **Cargo targets in the main checkouts of registered repositories**
//!   (directories named `target` up to three levels deep, never inside a
//!   hidden directory or `node_modules`), only when Git says the directory
//!   is untracked (no tracked file in it) and ignored;
//! - **empty leftover worktree roots** in Aethyme's `worktrees` containers.
//!
//! A Cargo target is only ever a directory carrying Cargo's `CACHEDIR.TAG`
//! (the standard signature). It is in use while a build holds one of its
//! profiles' `.cargo-lock` files (Cargo's own build lock, `flock`), and it
//! counts as used at the newest of: the modification times of the target,
//! its profiles and their `.fingerprint`, `deps`, `build` and `incremental`
//! directories (any compile renames new files into them; since Cargo 1.100
//! only into the unit's own directory, so the newest unit's `fingerprint`
//! counts too), and the access and
//! modification times of `.rustc_info.json` (Cargo reads it on every
//! invocation) and of each `.cargo-lock`. Directory access times are never
//! read: this step lists those directories itself. One unused for the max
//! age is renamed aside while this worker holds every profile's lock (a
//! build starting then waits), and deleted after; one in use within the max
//! age keeps its newest generations, and the superseded generations of its
//! local packages unused for the max age are pruned, again only under every
//! profile's lock ([`crate::cargo_target_prune::UnitScope::Worker`]).
//! Removal costs a rebuild, never a wrong result. The profiles are listed
//! and the last use read again once the locks are held, so a build that ran
//! just before is seen; a profile directory counts as soon as it holds
//! `.cargo-lock`, which Cargo creates first. Known limit: a Cargo process
//! already blocked on a lock the worker holds opened the lock file by path
//! before the rename; once the worker releases it, that process holds a lock
//! on the renamed (doomed) tree, not on the new target it then builds into,
//! so a second build starting at the same moment is not excluded from it.
//! Each builds correct output; at worst one rebuilds.
//!
//! A leftover worktree root is a directory in `<host state, host cache or
//! storage root>/worktrees` that no registered repository still uses (no
//! registered worktree root whose repository exists there, and its
//! `.aethyme-worktree-root.json`, if any, names a repository that is gone, or
//! it is a quick-test pool), that holds Aethyme's own names (evidence it is
//! one), nothing but Aethyme's markers and empty directories (no session, no
//! recovery archive, no file of anyone's), and nothing in it changed for
//! the max age. It is scanned again right before it is deleted.

use super::check::WorkerLock;
use super::evict::duration_ms;
use super::{Budgets, Root, RootKind, evict};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

mod age_pass;
mod build_dir_verdict;
mod candidate_listing;
mod counters;
mod git_checks;
mod leftover_removal;
mod leftover_verdict;
mod marker_checks;
#[cfg(test)]
mod per_unit_tests;
mod profile_locks;
mod report_types;
mod step;
mod target_removal;
#[cfg(test)]
mod tests;

pub use age_pass::run;
pub use build_dir_verdict::BuildDirFacts;
pub use build_dir_verdict::BuildDirVerdict;
pub use build_dir_verdict::judge_build_dir;
use candidate_listing::Found;
use candidate_listing::main_checkout_targets;
use candidate_listing::profiles;
use candidate_listing::scratch_targets;
use counters::kept_in_use_counter;
use counters::kept_unproven_counter;
use counters::pruned_counter;
use counters::removed_counter;
use git_checks::untracked_and_ignored;
#[cfg(test)]
use git_checks::untracked_and_ignored_inheriting;
pub use leftover_verdict::LeftoverFacts;
pub use leftover_verdict::MarkerScan;
pub use leftover_verdict::judge_leftover_root;
use marker_checks::is_real_directory;
use marker_checks::names;
pub use marker_checks::scan_markers;
#[cfg(test)]
use profile_locks::lock_profiles;
use profile_locks::lock_then_read;
pub use report_types::ArtifactAgeReport;
pub use report_types::ClassOutcome;
use step::Step;

/// The longest one pass spends on this step, deletion included.
pub const ARTIFACT_AGE_BUDGET: Duration = Duration::from_secs(60);

/// The class names this step reports under.
pub const SESSION_SCRATCH_BUILD: &str = "session_scratch_build";

pub const MAIN_CHECKOUT_TARGET: &str = "main_checkout_target";

pub const LEFTOVER_WORKTREE_ROOT: &str = "leftover_worktree_root";

/// Entries read from one directory listing, at most.
const LISTING_MAX: usize = 4_096;

/// How deep below a main checkout targets are looked for.
const MAIN_CHECKOUT_DEPTH: usize = 3;

/// Directories listed per main checkout, at most.
const MAIN_CHECKOUT_DIRECTORIES_MAX: usize = 512;

/// Scratch directories looked into per worktree root, at most.
const SCRATCH_ENTRIES_MAX: usize = 1_024;

/// Entries a leftover worktree root may hold, at most, to be judged.
const LEFTOVER_ENTRIES_MAX: usize = 256;

/// How deep a leftover worktree root is scanned.
const LEFTOVER_DEPTH_MAX: usize = 8;

/// The beginning of the cargo configuration the broker writes beside
/// session worktrees (`WORKTREE_CARGO_CONFIG`).
const BROKER_CARGO_CONFIG_PREFIX: &str = "# Written once by the Aethyme broker";

/// A test hook run on a target's path.
#[cfg(test)]
pub(super) type TargetHook = Box<dyn Fn(&Path)>;

#[cfg(test)]
thread_local! {
    /// Test hook: runs on a target's path after its profiles were first
    /// listed, just before their build locks are taken.
    pub(super) static BEFORE_LOCK_FOR_TEST: std::cell::RefCell<Option<TargetHook>> =
        const { std::cell::RefCell::new(None) };
}
