//! `aethyme broker advanced main-checkout rescue`: unstick a primary checkout
//! that the sync holds forever, without losing anything.
//!
//! On 2026-12-08 Mockup's primary checkout had sat 16,910 commits behind its
//! default branch for a month, with two local commits and about 60 dirty or
//! untracked files, so every fast-forward attempt held. The recovery was done
//! by hand; this module is that recovery as one command.
//!
//! A plan (the default) reads and prints. `--apply` then, in this order:
//!
//! 1. takes the move marker the sync itself uses ([`write_marker_new`]), so a
//!    concurrent sync, or a second rescue, finds a move in progress;
//! 2. snapshots HEAD, the staged state and every unstaged and untracked
//!    (non-ignored) file into one commit, using private index files only: the
//!    real index is read and never written;
//! 3. points `refs/heads/rescue/main-checkout-<UTC date>-<head7>` at it;
//! 4. verifies that the snapshot tree is the working tree (zero difference),
//!    and refuses, leaving nothing behind, on any;
//! 5. writes `.git/aethyme-rescue/<name>.bundle` and `git bundle verify`s it;
//! 6. resets the checkout to the already-fetched upstream default branch
//!    (fetching only with `--fetch`);
//! 7. removes an untracked file only when the snapshot holds that exact path
//!    with that exact content; everything else stays;
//! 8. records the outcome in the main-checkout sync state.
//!
//! It refuses when the checkout is not on the default branch, when an
//! adopted session is in use on it, when a merge, rebase, cherry-pick,
//! revert or bisect is in progress, when an unresolved move marker exists, or
//! when the snapshot cannot be verified. It never pushes, never deletes an
//! ignored file, and never touches the broker's own state under `.aethyme/`:
//! untracked files there are neither saved nor removed.

use super::*;
use crate::git::{GitError, SnapshotGitCall, run_snapshot_git};
use serde::Serialize;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet};
use std::ffi::OsStr;
use std::path::PathBuf;

mod apply_removal;
mod branch_writes;
mod bundle;
mod flow;
mod git_calls;
mod git_reads;
mod inspection;
mod naming;
mod outcome;
mod render;
mod report_rows;
mod snapshot;
mod status_parse;
#[cfg(test)]
mod tests;
mod verification;

use apply_removal::apply;
use branch_writes::create_branch;
use branch_writes::withdraw;
use bundle::write_bundle;
use flow::finish;
pub(crate) use flow::rescue;
#[cfg(test)]
pub(crate) use flow::rescue_with;
use inspection::inspect;
use naming::nul_paths;
use naming::pick_name;
use naming::refuse_oversized;
use outcome::record_outcome;
use outcome::recovery_commands;
pub(crate) use render::render_text;
use snapshot::snapshot;
pub(crate) use status_parse::exit_code;
use status_parse::is_runtime_untracked;
use status_parse::parse_status;
use verification::verify;

/// Version of the JSON report shape.
pub(crate) const REPORT_SCHEMA: u32 = 1;

/// Paths or commits a report lists per category, at most.
const LIST_CAP: usize = 20;

/// Directory under the git common directory that holds the bundles.
const RESCUE_DIR: &str = "aethyme-rescue";

/// Untracked content above this is refused: the bundle would carry it.
const UNTRACKED_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Largest paths a `snapshot_too_large` refusal names.
const LARGEST_NAMED: usize = 5;

/// Branch-name suffixes tried when a rescue branch of that name exists.
const NAME_ATTEMPTS: usize = 100;

const IDENTITY: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "aethyme"),
    ("GIT_AUTHOR_EMAIL", "aethyme@localhost"),
    ("GIT_COMMITTER_NAME", "aethyme"),
    ("GIT_COMMITTER_EMAIL", "aethyme@localhost"),
];

/// What the command was asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Request {
    /// Execute; without it nothing is changed.
    pub(crate) apply: bool,
    /// Fetch the default branch first. Only with `apply`.
    pub(crate) fetch: bool,
}

/// Points where a test can change the checkout, as a concurrent writer would.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    /// The snapshot commit exists; it has not been verified.
    AfterSnapshot,
    /// The snapshot is verified and the bundle written; the final check has
    /// not run.
    AfterBundle,
    /// The final check passed; the checkout has not moved.
    BeforeReset,
}

/// Why nothing was done (or what stopped the rescue).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Refusal {
    /// Stable machine-readable class.
    pub(crate) reason: &'static str,
    pub(crate) message: String,
}

impl From<GitError> for Refusal {
    fn from(error: GitError) -> Self {
        Self::new("git_failed", first_line(&error))
    }
}

impl From<std::io::Error> for Refusal {
    fn from(error: std::io::Error) -> Self {
        Self::new("io_failed", error.to_string())
    }
}

type Outcome<T> = Result<T, Refusal>;

/// A capped list of paths (or commit lines) with its true size.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Listed {
    pub(crate) count: u64,
    pub(crate) paths: Vec<String>,
    pub(crate) omitted: u64,
}

/// What the rescue saves.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Saves {
    /// Commits of the checkout that its upstream does not contain
    /// (`<short sha> <subject>`).
    pub(crate) local_commits: Listed,
    /// Paths with a staged change.
    pub(crate) staged: Listed,
    /// Paths with an unstaged change.
    pub(crate) unstaged: Listed,
    /// Untracked, non-ignored files.
    pub(crate) untracked: Listed,
}

/// What the rescue names and writes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Rescued {
    pub(crate) branch: Option<String>,
    pub(crate) reference: Option<String>,
    pub(crate) bundle: Option<String>,
    pub(crate) snapshot_commit: Option<String>,
    pub(crate) snapshot_tree: Option<String>,
}

/// The stable report of one run, `--json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct RescueReport {
    pub(crate) schema_version: u32,
    /// `plan` or `apply`.
    pub(crate) mode: &'static str,
    /// `planned`, `rescued`, `refused` or `interrupted`.
    pub(crate) outcome: &'static str,
    pub(crate) refusal: Option<Refusal>,
    pub(crate) checkout: String,
    pub(crate) branch: Option<String>,
    pub(crate) upstream_ref: Option<String>,
    pub(crate) head: Option<String>,
    pub(crate) upstream_head: Option<String>,
    /// Upstream commits the checkout lacks.
    pub(crate) behind: Option<u64>,
    /// Checkout commits the upstream lacks.
    pub(crate) ahead: Option<u64>,
    pub(crate) fetched: bool,
    pub(crate) saves: Saves,
    /// Untracked entries under `.aethyme/` (and the broker's own files):
    /// neither saved nor removed.
    pub(crate) runtime_state_untouched: u64,
    pub(crate) rescue: Rescued,
    /// The commit the checkout stands on after the rescue.
    pub(crate) moved_to: Option<String>,
    /// Untracked files removed because the snapshot holds them exactly.
    pub(crate) removed_untracked: u64,
    /// Saved untracked files left in place because they changed or are not
    /// a plain file.
    pub(crate) kept_untracked: Listed,
    /// How to get anything back, and the push command (never run).
    pub(crate) recovery: Vec<String>,
    pub(crate) notes: Vec<String>,
}

/// Everything a plan reads, once.
struct Inspection {
    branch: String,
    upstream_ref: String,
    upstream_commit: String,
    head: String,
    behind: u64,
    ahead: u64,
    staged: Vec<String>,
    unstaged: Vec<String>,
    /// Untracked, non-ignored, outside `.aethyme/`: saved.
    saved_untracked: Vec<String>,
    runtime_untracked: u64,
    commits: Vec<String>,
    /// Short branch name of the rescue, `rescue/main-checkout-…`.
    name: String,
    fetched: bool,
}

/// The parsed `status --porcelain=v1 -z`.
#[derive(Debug, Default)]
struct Status {
    staged: Vec<String>,
    unstaged: Vec<String>,
    untracked: Vec<String>,
    unmerged: Vec<String>,
}

/// Private temp files (indexes, pathspec lists) under the common directory,
/// removed with their `.lock` siblings on every exit.
struct Ctx<'a> {
    folder: &'a Path,
    common: PathBuf,
    index_dir: PathBuf,
    temp: RefCell<Vec<PathBuf>>,
}

impl Drop for Ctx<'_> {
    fn drop(&mut self) {
        for path in self.temp.borrow().iter() {
            std::fs::remove_file(path).ok();
            let mut lock = path.as_os_str().to_owned();
            lock.push(".lock");
            std::fs::remove_file(PathBuf::from(lock)).ok();
        }
    }
}

/// The private index and the commit built from it.
struct Snapshot {
    commit: String,
    tree: String,
    index: PathBuf,
}
